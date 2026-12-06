Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-catalog-list-inference-profiles
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-catalog-list-inference-profiles
Issue-Shape-Id: com.amazonaws.bedrock#AmazonBedrockControlPlaneService
Issue-Key: bedrock|ListInferenceProfiles|2xx->2xx|$.inferenceProfileSummaries[*]
Issue-Commit: 3b24b75e6a4b9112a28cb95ed509390318ef1dd3

# bedrock ListInferenceProfiles system-defined profile catalog diverges from AWS in membership and ordering

> _Note: this issue was identified against the code base at commit `3b24b75e6a4b9112a28cb95ed509390318ef1dd3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListInferenceProfiles

## Description
Cause 1 of 1: GET /inference-profiles answers 200, but the body's `inferenceProfileSummaries` list is a different catalog from the one AWS serves: the set of SYSTEM_DEFINED cross-region inference profiles the emulator seeds, and the order it serves them in, do not match AWS. Only the first two entries agree; every position from index 2 onward differs, and AWS's list is the longer one (the recording carries at least 94 summaries, indices 2..93 all diverge).

AWS: Smithy: ListInferenceProfiles -> HTTP GET /inference-profiles, 200, output ListInferenceProfilesResponse.inferenceProfileSummaries: list<InferenceProfileSummary>, paginated (inputToken nextToken / outputToken nextToken / pageSize maxResults / items inferenceProfileSummaries), filterable by the `type` query member (InferenceProfileType = SYSTEM_DEFINED | APPLICATION). InferenceProfileSummary requires inferenceProfileName, inferenceProfileArn, models, inferenceProfileId, status and type, with optional description/createdAt/updatedAt (@timestampFormat date-time). The model does not state WHICH profiles exist, so the catalog itself is recorded behavior only: with no type filter, AWS returns the account's full set of SYSTEM_DEFINED cross-region routing profiles — one profile per cross-region-routable foundation model, each `us.<modelId>`-style id with an inference-profile ARN in the caller's region/account and a `models` list naming the same foundation model in each region it routes to — in a stable order the emulator must reproduce position-for-position. The recording shows the profiles the emulator omits entirely include the Meta Llama cross-region profiles (e.g. a SYSTEM_DEFINED profile whose inferenceProfileId is the us.-prefixed Llama 3.1 70B Instruct id, named "US Meta Llama 3.1 70B Instruct", description of the form "Routes requests to <model display name> in us-east-1, us-east-2 and us-west-2.", models = that foundation model's ARN in us-east-1, us-east-2 and us-west-2, status ACTIVE, type SYSTEM_DEFINED), and that AWS's createdAt and updatedAt for a profile are independent values (the profile's creation time and its last-update time), not the same instant.

Emulator: the replay reports a value_mismatch/missing at `$.inferenceProfileSummaries[i]` for every i in 2..93. At the position where AWS serves the Llama 3.1 70B cross-region profile the emulator serves an entirely different profile (a Claude Opus cross-region profile), i.e. its seeded catalog has fewer members, a different membership (no Meta Llama profiles) and a different order; past the end of its own shorter list the expected entries are simply absent (`missing ... got None`). Each profile it does serve carries updatedAt equal to its createdAt.

Why: a client that lists inference profiles to discover what it can invoke gets a catalog that neither contains the profiles AWS offers nor presents them in AWS's order. Code that picks a profile by index or by scanning for a model family (any Meta Llama cross-region profile, for instance) finds nothing and fails, and a paginated walk with maxResults returns different pages than against AWS, so page-boundary and nextToken logic cannot be exercised faithfully. Fixtures that assert on the profile at a given position fail even though the operation "succeeds".

Fix: the bedrock control-plane seed data behind ListInferenceProfiles — the SYSTEM_DEFINED inference-profile catalog the ListInferenceProfiles handler reads (the same store GetInferenceProfile resolves against) — must be extended to the full set of cross-region profiles AWS lists and serve them in AWS's order, with each profile's ARN/id/name/description/models derived from its routed foundation model and its regions, and createdAt and updatedAt stored as separate values. This is the inference-profile sibling of the already-open issue "bedrock ListFoundationModels model catalog body diverges from AWS across membership, branding, lifecycle and capability blocks" (20261206T001322Z-bedrock-listfoundationmodels-model-catalog-body-diverges-from-aws.md), which owns the ListFoundationModels catalog only and does not cover ListInferenceProfiles.

Traces: bedrock-catalog-list-inference-profiles#task#1 (ListInferenceProfiles, expected 200 / actual 200, body mismatch at $.inferenceProfileSummaries[2..93]).

## Evidence
Fixture bedrock-catalog-list-inference-profiles, step task#1 (ListInferenceProfiles, GET /inference-profiles).

Status: expected 200, actual 200 — the divergence is entirely in the body.

Diverging paths (from the replay divergence key): $.inferenceProfileSummaries[2] through $.inferenceProfileSummaries[93] — 92 positions, i.e. every entry after the first two.

Example, $.inferenceProfileSummaries[7]:
  expected (AWS) {'inferenceProfileId': 'us.meta.llama3-1-70b-instruct-v1:0', 'inferenceProfileName': 'US Meta Llama 3.1 70B Instruct', 'description': 'Routes requests to Meta Llama 3.1 70B Instruct in us-east-1, us-east-2 and us-west-2.', 'inferenceProfileArn': 'arn:aws:bedrock:<region>:<account>:inference-profile/us.meta.llama3-1-70b-instruct-v1:0', 'models': [meta.llama3-1-70b-instruct-v1:0 in us-east-1, us-east-2, us-west-2], 'status': 'ACTIVE', 'type': 'SYSTEM_DEFINED', 'createdAt': <creation time>, 'updatedAt': <distinct last-update time>}
  actual (emulator) a Claude Opus 4.1 cross-region profile ('us.anthropic.claude-opus-4-1-20250805-v1:0') with createdAt == updatedAt.

$.inferenceProfileSummaries[8]: expected the us.-prefixed Meta Llama 3.3 70B Instruct SYSTEM_DEFINED profile; the emulator serves something else. Positions past the end of the emulator's shorter list report `missing (expected {...}, got None)`.

(The ARN account id, region, and the concrete timestamps above are values from one recording — the requirement is the profile set, the per-profile field derivation and the list order, not those literals.)

## Steps to Reproduce
1. Boot the emulator from this checkout and let the bedrock control plane serve.
2. Replay fixture bedrock-catalog-list-inference-profiles, step task#1 — or call the operation directly: GET /inference-profiles (aws bedrock list-inference-profiles), with no type filter.
3. Compare the returned inferenceProfileSummaries list to the recorded AWS response element-by-element: entries 0 and 1 agree; from index 2 on, the profile at each position is a different profile, and the emulator's list ends well before AWS's (expected entries up to index 93 come back as None).
4. In particular, search the response for a SYSTEM_DEFINED profile whose inferenceProfileId is the us.-prefixed Meta Llama 3.1 70B Instruct id: AWS returns one, the emulator returns none.
5. Also note each returned profile's createdAt and updatedAt are the same instant, whereas AWS reports distinct creation and last-update times.
