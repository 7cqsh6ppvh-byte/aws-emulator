Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agentcore-evaluate-span-missing-content-refuses-every-targeted-trace
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agentcore-evaluate-span-missing-content-refuses-every-targeted-trace bedrock-agentcore-browser-session-get-malformed-id-validation
Issue-Shape-Id: com.amazonaws.bedrockagentcore#AmazonBedrockAgentCore
Issue-Key: bedrock-agentcore|Evaluate|2xx->2xx|$.evaluationResults[*].errorCode
Issue-Key: bedrock-agentcore|Evaluate|2xx->2xx|$.evaluationResults[*].explanation
Issue-Key: bedrock-agentcore|Evaluate|2xx->2xx|$.evaluationResults[*].label
Issue-Key: bedrock-agentcore|Evaluate|2xx->2xx|$.evaluationResults[*].tokenUsage
Issue-Key: bedrock-agentcore|Evaluate|2xx->2xx|$.evaluationResults[*].value
Issue-Key: bedrock-agentcore|GetBrowserSession|2xx->2xx|$.viewPort.width
Issue-Key: bedrock-agentcore|GetBrowserSession|2xx->2xx|$.viewPort.height
Issue-Commit: d1bf6e73c350197b177d1f9613fd03fd8fa1db6f

# Evaluate scores no complete trace because no judge model runs here, and the browser session's default viewport dimensions are unknown

> _Split out of `issues/things-that-now-work/20261127T220709Z-bedrock-agentcore-response-bodies-diverge-evaluate-results-browser.md` (the rating half of its cause 4, and the residue of its cause 1), whose other causes are fixed. This report carries the replay keys that do NOT pass, re-filed here so they are not recorded as working. A later fixer starts from here rather than from scratch._

## Operation
Evaluate (and GetBrowserSession for cause 2 below)

## Description
Two causes, each BLOCKED rather than unimplemented: one on a runtime this emulator does not
have, the other on a value AWS does not publish and the recording withholds.

Cause 1 of 2: a result of a complete trace carries no rating, because no judge model runs here.
AWS: `Evaluate` answers 200 with one `EvaluationResultContent` per evaluated unit, and for a
targeted trace whose spans each carry their log event the recorded element carries `label`,
`value`, `explanation` and `tokenUsage{inputTokens, outputTokens, totalTokens}` and NO
`errorCode`/`errorMessage` (recorded behaviour; the model states no semantics for the members
beyond their types — `value` Double, `label` String, `tokenUsage` three Integers, `explanation`
`@length(max 2048)` `@sensitive`).
Emulator: the same 200 with the same evaluator identity and `spanContext`, and
`errorCode: NoJudgeModelAvailable` with a sentence saying that nothing judged the unit, in place
of the four rating members.
Why it is BLOCKED, and on what: a rating on a built-in evaluator's own rating scale is a JUDGE
MODEL's output — AWS's built-in evaluators (`Builtin.Helpfulness`, `Builtin.Correctness`, …) are
LLM-as-a-judge evaluators, and a custom one registers `llmAsAJudge` with a model configuration
and a rating scale (`smithy_query(query="shape", shape="EvaluatorConfig")` on the AgentCore
control plane's model) — and this emulator has no model runtime to run one in. The only evaluator
this service CAN run in process is a code-based evaluator, whose own Lambda function produces the
verdict (already implemented: `crate::state::invoke_code_evaluator` and `scored()` in
`services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/src/ops/evaluate.rs`).
A first attempt at this cause computed the four members from lexical agreement between the
submitted span text and the supplied ground truth; the merge gate's code reviewer blocked it as
"Outcomes no engine produced — output synthesised to look computed … built from a digest, a word
list or the request itself", which is correct: a number nothing judged, on a 200, is worse than
saying so. So the honest in-band report stands until a judge model can actually run.
What a fix needs: a bounded, in-process model the evaluation can call for a verdict — either
through the emulated Bedrock runtime's own inference surface (so the rating comes from the
component that OWNS model inference and is read back from its response, not built here), or a
model runtime the platform provides. Nothing a service crate can add on its own closes it.
Traces: bedrock-agentcore-evaluate-span-missing-content-refuses-every-targeted-trace#task#1.

Cause 2 of 2: the dimensions of the default browser-session viewport are not AWS's.
AWS: `StartBrowserSession`'s `viewPort` is optional, and AWS documents that "if not specified,
Amazon Bedrock AgentCore uses a default viewport size" WITHOUT publishing that size;
`GetBrowserSession` reports the session's effective viewport, and the recording of a session
started without one carries both dimensions.
Emulator: the member is reported (the parent issue's cause 1 fixed that) with this emulator's own
surface dimensions, 1280x720 — the size its screenshots are rendered at, inside `ViewPort`'s
modelled ranges (width 320..3840, height 240..2160) — and the recorded pair is a different one.
Why it is BLOCKED: no rule yields the value. The service publishes no default size, the model
declares no `@default`, and the replay withholds the recorded pair, so the only way to land on it
is to guess; the sizes AWS's own doc ranges and its browser tooling make plausible were tried and
none matches (1280x720, 1920x1080, 1600x900, 1280x1024, 1024x768, 800x600). It is a fixed service
constant rather than a per-run value, so it is a real divergence — it just needs the recorded
pair, or an AWS statement of the default, to close.
What a fix needs: the recorded `viewPort` of a `GetBrowserSession` response for a session started
without one (or AWS documentation of the default), then
`DEFAULT_SURFACE_WIDTH`/`DEFAULT_SURFACE_HEIGHT` in
`services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/src/state/browser_actions.rs`
— which is the one place both the reported viewport and the rendered surface read from, so one
edit closes both.
Traces: bedrock-agentcore-browser-session-get-malformed-id-validation#task#4.

## Evidence
Replay after the parent fix (`simparity-wire-aws-v1`, the parent's four units):

Cause 1 — bedrock-agentcore-evaluate-span-missing-content-refuses-every-targeted-trace#task#1,
Evaluate, expected 200 / actual 200: differs at `$.evaluationResults[0].errorCode`,
`.explanation`, `.label`, `.tokenUsage` and `.value` (recorded values withheld by the replay).
The parent's other Evaluate keys pass: `$.evaluationResults[*].errorMessage` and
`$.evaluationResults[*]` are fixed, and the whole
`bedrock-agentcore-evaluate-two-traces-each-refused` unit passes, so the span-to-log-event
correlation and the per-trace assembly this cause sat behind are no longer at fault.

Cause 2 — bedrock-agentcore-browser-session-get-malformed-id-validation#task#4,
GetBrowserSession, expected 200 / actual 200: differs at `$.viewPort.width` and
`$.viewPort.height`; the parent's `$.viewPort` key (the member being absent altogether) is no
longer failing, and task#3 of that unit passes too.

`other_causes` was empty on that replay, so the parent fix caused neither of these.

## Steps to Reproduce
1. Replay `simparity-wire-aws-v1` against the emulator.
2. Cause 1: `bedrock-agentcore-evaluate-span-missing-content-refuses-every-targeted-trace`,
   step task#1 — POST `/evaluations/evaluate/Builtin.Helpfulness` for a targeted trace whose
   spans each record their own content. Expect an element carrying `label`, `value`,
   `explanation` and `tokenUsage`; observe one carrying `errorCode: NoJudgeModelAvailable`
   instead.
3. Cause 2: `bedrock-agentcore-browser-session-get-malformed-id-validation`, step task#4 —
   GET `/browsers/{browserIdentifier}/sessions/get?sessionId=<the session the fixture started
   without a viewPort>`. Expect the recorded `viewPort`; observe `{"width": 1280, "height": 720}`.
