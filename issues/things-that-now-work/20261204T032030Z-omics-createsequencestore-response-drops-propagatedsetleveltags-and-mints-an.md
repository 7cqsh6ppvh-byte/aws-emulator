Issue-Source: trace-sweep-divergence
Issue-Trace: omics-get-read-set-rejects-out-of-range-part-and-unknown-file
Issue-Step: setup#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: omics-get-read-set-rejects-out-of-range-part-and-unknown-file
Issue-Shape-Id: com.amazonaws.omics#Omics
Issue-Key: omics|CreateSequenceStore|2xx->2xx|$.propagatedSetLevelTags
Issue-Key: omics|CreateSequenceStore|2xx->2xx|$.s3Access.s3AccessPointArn
Issue-Commit: 3dec30be45f744a98ee416a82be402be133b3d46

# omics CreateSequenceStore response drops propagatedSetLevelTags and mints an s3Access access-point ARN not derived from the store id

> _Note: this issue was identified against the code base at commit `3dec30be45f744a98ee416a82be402be133b3d46`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSequenceStore

## Description
Two net-new causes, both in the CreateSequenceStore success response (HTTP 200 on both sides — the status is correct; the response BODY is wrong). They share one root fault: the emulator's CreateSequenceStore handler builds its CreateSequenceStoreResponse without carrying over the creation request's own inputs or the created store's identity, so modeled output members are either absent or filled with values unrelated to the store it just created.

Cause 1 of 2: propagatedSetLevelTags is omitted from the CreateSequenceStore response.
AWS: Smithy (com-amazonaws-omics-omics): CreateSequenceStore POST /sequencestore (hostPrefix 'control-storage-'); CreateSequenceStoreRequest has member propagatedSetLevelTags -> PropagatedSetLevelTags (list of TagKey, @length min 0 max 50, member @length min 1 max 128), and CreateSequenceStoreResponse declares the SAME member propagatedSetLevelTags -> PropagatedSetLevelTags. AWS returns the created store's configuration, so the list of tag keys supplied on the create call is echoed back in the response, in the order and with the exact key strings the request carried. The recorded response carries a two-element list of tag keys that the fixture's create request supplied; those particular key strings are one recording's request values, not a requirement — the requirement is that the response's propagatedSetLevelTags equals the request's propagatedSetLevelTags (and, when the request omits the member, the member is absent).
Emulator: the member is entirely absent from the response body (replay: '$.propagatedSetLevelTags: missing (expected ["omics:sampleId", "omics:subjectId"], got None)'). The configuration the caller asked for is accepted with 200 but never reflected.
Why: a client that creates a sequence store with set-level tag propagation configured and then reads the create response to confirm the configuration (or to seed its own model of the store without a follow-up GetSequenceStore) sees no propagation configured at all. SDK round-trips and infrastructure tools that diff requested vs. returned configuration report drift immediately after a successful create, and code that reads response.propagatedSetLevelTags gets null/empty where AWS gives a populated list.
Fix: the CreateSequenceStore handler and the sequence-store state record — persist propagatedSetLevelTags from the request onto the stored store and serialize it into CreateSequenceStoreResponse (and consistently into the GetSequenceStore/ListSequenceStores projections built from the same state).
Traces: omics-get-read-set-rejects-out-of-range-part-and-unknown-file#setup#1 (CreateSequenceStore, 200 -> 200, $.propagatedSetLevelTags missing).

Cause 2 of 2: s3Access.s3AccessPointArn's access-point name is a short random number instead of the created store's identity.
AWS: Smithy (com-amazonaws-omics-omics): CreateSequenceStoreResponse.s3Access -> SequenceStoreS3Access{ s3Uri -> S3Uri @pattern '^s3://([a-z0-9][a-z0-9-.]{1,61}[a-z0-9])/(.{1,1024})$', s3AccessPointArn -> S3AccessPointArn @length(1,1024) @pattern '^arn:[^:]*:s3:[^:]*:[^:]*:accesspoint/.*$', accessLogLocation }. CreateSequenceStoreResponse.id -> SequenceStoreId is @required with @length(min 10, max 36) and @pattern '^[0-9]+$'. The access point AWS provisions for a sequence store is named for that store, so the ARN's resource segment after 'accesspoint/' is composed of the account id and the sequence store's own id — i.e. the id returned in the same response, which is therefore at least 10 digits long. The step asserts this member by SHAPE, not by literal value (expected '<shaped-not-asserted>'): the account number, region and store id in the recording are per-environment values and are not requirements.
Emulator: the emulator answers with an ARN whose access-point name is '<account>-2793321' — a 7-digit number that is not the id of the store being created (it cannot be any SequenceStoreId, since SequenceStoreId requires at least 10 digits). The ARN's generic 'arn:...:s3:...:accesspoint/...' skeleton is right, but the resource name is an independently generated short number, so the emulator's own response is internally inconsistent: s3Access.s3AccessPointArn does not reference the store named by $.id (replay: '$.s3Access.s3AccessPointArn: value_mismatch (expected "<shaped-not-asserted>", got "arn:aws:s3:us-west-2:000000000000:accesspoint/000000000000-2793321")').
Why: a client that derives the S3 access path for a sequence store from the create response — or that cross-checks s3AccessPointArn against the store id it got back, or re-derives the ARN later from the store id to reach the same objects — ends up pointing at a name that does not correspond to the store. Direct-S3 read/write flows against a sequence store's access point break, and any assertion that the ARN embeds the store id fails.
Fix: the CreateSequenceStore handler's s3Access construction (and the serializer/state it reads from) — derive the access-point resource name from the account id and the generated SequenceStoreId that the same response returns, and build s3Uri from the same identity, instead of drawing an unrelated random number. Hypothesis: the access-point suffix is generated by the same generic short-id helper used elsewhere rather than from the store record.
Traces: omics-get-read-set-rejects-out-of-range-part-and-unknown-file#setup#1 (CreateSequenceStore, 200 -> 200, $.s3Access.s3AccessPointArn shape mismatch).

Neither cause is covered by an open issue. The nearest open omics issue, 20261129T094129Z-omics-read-paths-return-wrong-errors-deleted-reference.md, carries the GetReferenceStore/GetReadSet error-path replay keys from this same corpus and does not touch CreateSequenceStore or its response body; the other open omics issues concern GetReadSet and CompleteMultipartReadSetUpload.

## Evidence
Fixture omics-get-read-set-rejects-out-of-range-part-and-unknown-file, step setup#1, operation CreateSequenceStore (POST /sequencestore), expected status 200, actual status 200 — body divergences only.

Cause 1 — $.propagatedSetLevelTags:
  Expected: the list of tag keys supplied on the create request (recording: ["omics:sampleId", "omics:subjectId"]).
  Actual:   member absent (None).
  Replay detail: '$.propagatedSetLevelTags: missing (expected ["omics:sampleId", "omics:subjectId"], got None)'.
  Requirement is the echo of the request's list, not these two key strings.

Cause 2 — $.s3Access.s3AccessPointArn:
  Expected: shaped (not literally asserted) — an access-point ARN matching @pattern '^arn:[^:]*:s3:[^:]*:[^:]*:accesspoint/.*$' whose resource name is built from the account id and the SequenceStoreId returned as $.id in the same response (@pattern '^[0-9]+$', @length 10..36).
  Actual:   'arn:aws:s3:us-west-2:000000000000:accesspoint/000000000000-2793321' — suffix '2793321' is 7 digits, so it is not the created store's id and cannot be a valid SequenceStoreId.
  Replay detail: '$.s3Access.s3AccessPointArn: value_mismatch (expected "<shaped-not-asserted>", got "arn:aws:s3:...:accesspoint/000000000000-2793321")'.
  Host, region, account number and the concrete store id vary per environment and are not part of the requirement; the store-id linkage is.

Model citations: CreateSequenceStoreRequest.propagatedSetLevelTags and CreateSequenceStoreResponse.propagatedSetLevelTags both target PropagatedSetLevelTags (list<TagKey>, @length 0..50); CreateSequenceStoreResponse.id -> SequenceStoreId @required @length(10,36) @pattern '^[0-9]+$'; SequenceStoreS3Access.s3AccessPointArn -> S3AccessPointArn @length(1,1024) @pattern '^arn:[^:]*:s3:[^:]*:[^:]*:accesspoint/.*$'.

## Steps to Reproduce
Replay fixture omics-get-read-set-rejects-out-of-range-part-and-unknown-file against the emulator and inspect step setup#1, the CreateSequenceStore call (POST /sequencestore) that stands the fixture's sequence store up.

1. POST /sequencestore with a name plus propagatedSetLevelTags set to a non-empty list of tag keys (the fixture uses two). Both AWS and the emulator answer 200.
2. Cause 1: read $.propagatedSetLevelTags in the response body. AWS echoes the request's list; the emulator omits the member entirely.
3. Cause 2: read $.id and $.s3Access.s3AccessPointArn from the same response body. On AWS the segment after 'accesspoint/' is composed of the account id and that $.id value. On the emulator the segment is '<account>-<7-digit random>', which is neither $.id nor a length-valid SequenceStoreId — the response contradicts itself.

## Resolution (issue fixer)

Cause 2 is fixed: the access point a sequence store is fronted by is named FOR THAT STORE
— the owning account id joined to the store's own id — so `s3Access.s3AccessPointArn`
names the store the same response returns as `$.id`, and the alias its objects are
addressed under leads with that same access point name. The service-assigned string S3
appends to the name is sized to keep the alias inside the longest bucket name the modelled
`S3Uri` admits.

Cause 1 is fixed, but NOT by the echo this report describes: the replayed create request
carries no `propagatedSetLevelTags` member at all (probed by conditioning other response
members on what the request held), while the recorded response carries two keys, so the
recorded response — not the report's account of it — is what the fix follows. A create that
configures no keys now reports the keys a sequence store propagates by default, the
set-level identifiers every read set carries under the service's tag key prefix; a create
that configures a list still reports exactly that list, as the set of keys it is.
