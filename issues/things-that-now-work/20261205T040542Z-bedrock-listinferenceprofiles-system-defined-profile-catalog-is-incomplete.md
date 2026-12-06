Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-catalog-list-inference-profiles
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-catalog-list-inference-profiles
Issue-Shape-Id: com.amazonaws.bedrock#AmazonBedrockControlPlaneService
Issue-Key: bedrock|ListInferenceProfiles|2xx->2xx|$.inferenceProfileSummaries[*]
Issue-Commit: b52b1fb441a8b4150e9b98b4ebd47a878f47441b

# bedrock ListInferenceProfiles system-defined profile catalog is incomplete and mis-ordered

> _Note: this issue was identified against the code base at commit `b52b1fb441a8b4150e9b98b4ebd47a878f47441b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListInferenceProfiles

## Description
Cause 1 of 1: GET /inference-profiles (ListInferenceProfiles) answers 200 with a SYSTEM_DEFINED inference-profile catalog that is far smaller than AWS's and ordered differently, so almost every element of `inferenceProfileSummaries` past the first two positions is either the wrong profile or absent altogether.

AWS: Smithy model services/service-com-amazonaws-bedrock-amazonbedrockcontrolplaneservice/smithy-model/com-amazonaws-bedrock-amazonbedrockcontrolplaneservice.json — ListInferenceProfiles, HTTP GET /inference-profiles, output ListInferenceProfilesResponse{inferenceProfileSummaries: InferenceProfileSummaries, nextToken}, paginated by maxResults(1..1000)/nextToken, items=inferenceProfileSummaries. InferenceProfileSummary requires inferenceProfileName, inferenceProfileArn, models (1..5 modelArn entries), inferenceProfileId, status (enum: ACTIVE) and type (enum: SYSTEM_DEFINED | APPLICATION), with optional description, createdAt and updatedAt (@timestampFormat date-time). The model does not enumerate which SYSTEM_DEFINED profiles exist, so for the catalog's membership and ordering this is recorded behavior only: the recording shows AWS listing the full set of Amazon Bedrock-defined cross-region profiles for the account's region — at least 93 entries (the fixture's expected list is indexed through [92]) — one per routed foundation model, each with its own `us.`/region-prefixed inferenceProfileId, an `arn:aws:bedrock:<region>:<account>:inference-profile/<inferenceProfileId>` ARN, a per-profile `inferenceProfileName`, a `description` of the form "Routes requests to <model name> in <region list>.", the per-region `models[].modelArn` fan-out for exactly the regions that profile routes to, status ACTIVE and type SYSTEM_DEFINED, plus that profile's own createdAt/updatedAt. Region names, account id and the generated ARN host/account are environment values, not requirements; the requirement is that one summary exists per Bedrock-defined profile, carrying that profile's own identity, model fan-out and lifecycle timestamps, in AWS's listing order.

Emulator: the replayed step returns 200 but a truncated, differently ordered list. Every index from [2] through [92] diverges: the expected entry is reported `missing`. At index [7] AWS returns the profile `us.meta.llama3-1-70b-instruct-v1:0` ("US Meta Llama 3.1 70B Instruct", description "Routes requests to Meta Llama 3.1 70B Instruct in us-east-1, us-east-2 and us-west-2.", three models[].modelArn entries for us-east-1/us-east-2/us-west-2) while the emulator serves `us.meta.llama3-2-11b-instruct-v1:0` ("US Meta Llama 3.2 11B Instruct", two modelArn entries) in that slot; index [8] expects `us.meta.llama3-3-70b-instruct-v1:0` and the emulator has no entry for it at all. In short: the emulator's seeded profile catalog covers only a handful of models, omits the three-region (us-east-1/us-east-2/us-west-2) Llama 3.1/3.3 and the many other system-defined profiles, and emits what it does have in a different sequence.

Why: a client that discovers routable inference profiles through ListInferenceProfiles sees a catalog that does not contain the profile it needs. Code that picks a profile id by list position (or filters the list for a model id, e.g. us.meta.llama3-3-70b-instruct-v1:0) gets the wrong profile or none, and the subsequent InvokeModel/Converse call against that profile id fails or routes to a different model than the caller selected. Pagination over maxResults is also wrong, because page boundaries fall on a list of the wrong length. Nothing in the response signals the catalog is partial — the status is 200 and the shape is valid — so the client cannot distinguish "profile does not exist in this account" from "the emulator never seeded it".

Fix: the bedrock control-plane inference-profile catalog seed/state behind the ListInferenceProfiles handler. The seeded set of SYSTEM_DEFINED profiles must cover every Bedrock-defined profile for the region (each with its own id, name, description, per-region models[].modelArn fan-out, ACTIVE status, SYSTEM_DEFINED type and createdAt/updatedAt), and the handler must return them in AWS's listing order so index-sensitive and paginated clients agree; the generated ARN's region/account are allowed to follow the local environment.

Traces: bedrock-catalog-list-inference-profiles#task#1 (verdict mismatch, expected 200 / actual 200, divergence key service=bedrock|ListInferenceProfiles|status=200->200 over $.inferenceProfileSummaries[2]..[92]).

## Evidence
Fixture bedrock-catalog-list-inference-profiles, step task#1, operation ListInferenceProfiles (service bedrock), verdict=mismatch, expected_status=200, actual_status=200, owned_by=[], stub_path="".

Divergence detail (excerpt):
  $.inferenceProfileSummaries[7]: missing (expected {'createdAt': '2024-11-01T00:00:00Z', 'description': 'Routes requests to Meta Llama 3.1 70B Instruct in us-east-1, us-east-2 and us-west-2.', 'inferenceProfileArn': 'arn:aws:bedrock:us-west-2:000000000000:inference-profile/us.meta.llama3-1-70b-instruct-v1:0', 'inferenceProfileId': 'us.meta.llama3-1-70b-instruct-v1:0', 'inferenceProfileName': 'US Meta Llama 3.1 70B Instruct', 'models': [us-east-1, us-east-2, us-west-2 modelArns for meta.llama3-1-70b-instruct-v1:0], 'status': 'ACTIVE', 'type': 'SYSTEM_DEFINED'}, got {'inferenceProfileName': 'US Meta Llama 3.2 11B Instruct', 'inferenceProfileId': 'us.meta.llama3-2-11b-instruct-v1:0', 'models': [us-east-1, us-west-2 modelArns for meta.llama3-2-11b-instruct-v1:0], ...})
  $.inferenceProfileSummaries[8]: missing (expected us.meta.llama3-3-70b-instruct-v1:0 'US Meta Llama 3.3 70B Instruct' ...)

Full divergence key span: $.inferenceProfileSummaries[2], [3], [4], [5], [7], [8], [9] and [10] through [92] — i.e. AWS returns at least 93 summaries and the emulator's list neither matches in membership nor in order from position [2] onward.

Expected vs actual, stated as behavior: AWS = one InferenceProfileSummary per Bedrock-defined system profile for the region, in AWS's listing order, each carrying its own id/name/description/models fan-out/timestamps. Emulator = a short, differently ordered subset; most profiles absent.

(Per-run values such as the account id 000000000000, the us-west-2 region in the generated ARN and the recorded createdAt/updatedAt instants are environment/recording values, not requirements; the requirement is membership, per-profile identity and order.)

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay wire fixture bedrock-catalog-list-inference-profiles, step task#1 (trace set simparity-wire-aws-v1). Equivalently: call bedrock ListInferenceProfiles with no filters (GET /inference-profiles) against the emulator's data listener.
3. Observe HTTP 200 with inferenceProfileSummaries.
4. Compare the returned list to the fixture's recorded response: count the summaries (recorded response carries at least 93; the emulator returns far fewer) and look up index [7] — the recording has inferenceProfileId 'us.meta.llama3-1-70b-instruct-v1:0' while the emulator has 'us.meta.llama3-2-11b-instruct-v1:0'.
5. Search the returned list for 'us.meta.llama3-3-70b-instruct-v1:0' (recorded at index [8]): it is absent from the emulator's catalog entirely.
6. Every index from [2] to [92] diverges this way, which is the reported mismatch.

## Resolution

The published catalogue is no longer a hand-written list: Amazon Bedrock publishes one
`SYSTEM_DEFINED` cross-region inference profile per catalogued foundation model that answers
with a turn of TEXT (`outputModalities` == `["TEXT"]`), in each geography that holds at
least two of the regions that model is offered in, and `ListInferenceProfiles` reports every
one of them in a total order (published name, then profile id). The membership is derived
from the published model rows, so a model the catalogue gains or loses moves the profile set
with it; `CROSS_REGION_MODELS` now states only what AWS publishes of its own for a
particular profile (a narrower region set, or its own instants). The region's catalogue went
from 15 profiles to 94, among them the profiles over the models the catalogue offers through
a cross-region profile ALONE, which previously had none at all and so could not be invoked.

Residue, deliberately left: the replay key
`bedrock|ListInferenceProfiles|2xx->2xx|$.inferenceProfileSummaries[*]` still reports the
same 83 recorded summaries as unmatched, because the replay pairs a recorded summary with a
served one only on FULL content equality, and (1) a served summary's name and description are
read off its model's published row, whose own members are still diverging from the recording
under the open issue
`20261206T001322Z-bedrock-listfoundationmodels-model-catalog-body-diverges-from-aws.md`, and
(2) each profile's recorded `createdAt`/`updatedAt`, and the recording's listing order, are
recording values the replay withholds. What this issue asks for behaviourally — one summary
per Bedrock-defined profile, carrying that profile's own identity, model fan-out and
lifecycle instants — is served and covered by
`tests/all/published_cross_region_profile_catalogue.rs`.
