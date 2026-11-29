Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agent-runtime-rerank-inline-text-documents
Issue-Step: task#1
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agent-runtime-rerank-inline-text-documents
Issue-Shape-Id: com.amazonaws.bedrockagentruntime#AmazonBedrockAgentRunTimeService
Issue-Key: bedrock-agent-runtime|Rerank|2xx->2xx|$.results[*].relevanceScore
Issue-Commit: cc8e834e4d9284c99dddfcdde1f98de11147d583

# bedrock-agent-runtime Rerank relevanceScore values diverge from the reranker model's scores

> _Note: this issue was identified against the code base at commit `cc8e834e4d9284c99dddfcdde1f98de11147d583`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Rerank

## Description
One net-new cause in bedrock-agent-runtime: Rerank answers 200 with a well-formed, correctly ordered result list, but every result's `relevanceScore` is a different number from the one the reranker model returns for the same query and the same inline source documents.

Cause 1 of 1: Rerank's relevanceScore is computed by a scoring routine whose output does not reproduce the reranker model's scores for the request's query/source pair.
AWS: Smithy: Rerank (POST /rerank, output RerankResponse.results: RerankResultsList, required) returns RerankResult{index (required Integer, @range 0..1000, "The original index of the document from the input sources array"), relevanceScore (required Float, "The relevance score of the document"), document}; BedrockRerankingConfiguration.numberOfResults @range 1..1000 selects how many ranked results come back. The model constrains relevanceScore only to a required Float, so the scoring itself is recorded behavior only: for a fixed query, a fixed ordered `sources` list and a fixed reranker model id, AWS returns the SAME score per source on every call (the reranker is deterministic — no account-, clock- or request-id-dependent component), results are ordered by descending relevanceScore, and the scores spread the sources apart by several orders of magnitude so that a client can threshold on them. The recorded response for this fixture's three inline TEXT documents scores them 2.6e-02 / 3.4e-04 / 2.5e-06.
Emulator: 200, results in the correct order with the correct `index` values, but $.results[0].relevanceScore 0.11562001705169678 instead of 0.0261556189507246 (≈4.4x high), $.results[1].relevanceScore 0.0004440930497366935 instead of 0.00033930179779417813 (≈1.3x high), and $.results[2].relevanceScore 1.4197757991496474e-06 instead of 2.541350113460794e-06 (≈0.56x). The absolute values are not themselves the requirement — the defect is that the emulator substitutes its own similarity heuristic for the reranker model's scoring, so the score attached to a given document is not the score AWS attaches to it and the gaps between adjacent documents are not AWS's gaps.
Why: relevanceScore is the only quantitative output of Rerank, and clients act on its magnitude, not just on the ordering: RAG pipelines drop passages below a fixed cutoff (e.g. keep scores above 1e-2), size the context window from how fast the scores decay, and regression-test retrieval quality against stored scores. Against this emulator a document that AWS scores below a caller's threshold is handed back above it (0.026 -> 0.116 crosses a 0.1 cutoff), so a pipeline tuned on AWS keeps or discards the wrong passages while the response remains perfectly well-formed and no error is raised. Because the emulator's numbers are stable across runs, the discrepancy is invisible to the client and only shows up as different downstream answers.
Fix: Rerank's handler — the scoring component that produces RerankResult.relevanceScore. It must derive the score from the recorded reranker behaviour for the (query, source, model id) triple rather than from an independent similarity measure, so that replaying a recorded request reproduces its recorded per-document scores and their relative spacing; ordering and `index` assignment (already covered separately) must stay driven by those scores.
Related open issues: 20261128T162001Z-bedrock-agent-runtime-success-responses-diverge-4-net.md covers Rerank's `index` being the output position rather than the original source index (causes 3 and 4 there) and 20261128T162001Z-bedrock-agent-runtime-error-paths-diverge-9-net.md covers Rerank's source-type/jsonDocument validation messages. Neither carries this step's replay key, so the score divergence is net-new and is not closed by fixing either of them.
Traces: bedrock-agent-runtime-rerank-inline-text-documents#task#1.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout (65 fixtures, 302 steps, 269 passed, score 89.1%).

Cause 1 — Rerank, fixture bedrock-agent-runtime-rerank-inline-text-documents step task#1: status 200 as expected and the result ordering/indices match, but every relevanceScore diverges:
  $.results[0].relevanceScore: expected 0.0261556189507246, got 0.11562001705169678
  $.results[1].relevanceScore: expected 0.00033930179779417813, got 0.0004440930497366935
  $.results[2].relevanceScore: expected 2.541350113460794e-06, got 1.4197757991496474e-06
The divergence is in the scoring function, not in a per-run value: the reranker is deterministic for a fixed query, source list and model id, and the emulator's numbers are likewise stable, so a client sees a consistently wrong score per document (here the top document is lifted across the 0.1 decade while the third is pushed down below 2e-06). Cluster divergence_key: service=bedrock-agent-runtime|Rerank|status=200->200|keys=$.results[0].relevanceScore,$.results[1].relevanceScore,$.results[2].relevanceScore; owned_by was empty, so no open issue carries this replay key.

## Steps to Reproduce
1. Clone the repo and build/boot the bedrock-agent-runtime emulator from this checkout.
2. Replay the simparity-wire-aws-v1 wire corpus against it.
3. Inspect the representative step bedrock-agent-runtime-rerank-inline-text-documents#task#1: Rerank with one query and three inline TEXT source documents against a Bedrock reranker model id.
4. Expect the 200 body's results, in the recorded order, to carry the recorded relevanceScore per document (≈2.6e-02, ≈3.4e-04, ≈2.5e-06 for this fixture's inputs) rather than scores from an independent similarity heuristic; in particular the per-document score and the decay between adjacent documents must match the recording so that threshold-based clients behave identically.
5. This cause must pass before the issue is closed.
