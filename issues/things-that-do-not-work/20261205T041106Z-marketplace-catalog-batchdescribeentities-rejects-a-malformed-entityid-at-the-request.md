Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: marketplace-catalog.batch-describe-entities-invalid-entity-id-pattern-rejected marketplace-catalog.batch-describe-entities-partial-errors
Issue-Shape-Id: com.amazonaws.marketplacecatalog#AWSMPSeymour
Issue-Key: marketplace-catalog|BatchDescribeEntities|ValidationException
Issue-Commit: 9dc33b290303c2b365b4dcf1f82a73eae0dbf19e

# BatchDescribeEntities rejects a malformed EntityId at the request level instead of reporting it per item in Errors

> _Note: this issue was identified against the code base at commit `9dc33b290303c2b365b4dcf1f82a73eae0dbf19e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchDescribeEntities

## Description
Cause 1 of 1: BatchDescribeEntities applies the EntityRequest$EntityId pattern as a request-level input rejection, so a single malformed id aborts the whole batch instead of becoming one entry in the response's per-item Errors map. Failing checks: marketplace-catalog.batch-describe-entities-invalid-entity-id-pattern-rejected, marketplace-catalog.batch-describe-entities-partial-errors.

AWS: BatchDescribeEntities is a batch operation whose response shape carries a per-item error channel — Smithy: BatchDescribeEntitiesResponse has EntityDetails (map EntityId->EntityDetail) and Errors (map EntityId->BatchDescribeErrorDetail, documented as "A map of errors returned, with EntityId as the key and errorDetail as the value"). Recorded behavior: AWS answers HTTP 200 for a batch that contains a malformed EntityId, omits that id from EntityDetails, and places it in Errors keyed by the id as submitted, with ErrorCode "ValidationException" and ErrorMessage "Requested entity id '<EntityId>' is invalid. It should match with ^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$." — fixed text is "Requested entity id '", "' is invalid. It should match with ", and the pattern plus trailing "."; the only variable part is the EntityId copied verbatim from the request (the pattern itself is the modeled EntityId pattern, not a per-run value). AWS further distinguishes classes within the same Errors map: a well-formed EntityId that simply does not exist gets ErrorCode "ResourceNotFoundException" with ErrorMessage "Requested entity '<EntityId>' does not exist." (fixed text "Requested entity '" and "' does not exist.", variable part the requested id). The operation's modeled request-level ValidationException (httpError 422) is for malformed requests, not for an individual item's id.

Emulator: the request fails at the request level. botocore raises ValidationException: "An error occurred (ValidationException) when calling the BatchDescribeEntities operation: [Requested entity id 'bad entity id!' is invalid. It should match with ^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$.]" — i.e. the correct per-item message text is emitted, but as a modeled top-level error (non-2xx) rather than as an Errors entry inside a 200 response. In the mixed batch (one well-formed-but-missing id plus one malformed id) the same request-level exception is raised, so neither the ResourceNotFoundException entry for the missing id nor any EntityDetails content is returned; the well-formed items in the batch are discarded along with the malformed one.

Why: a client doing partial-success batch lookups gets nothing back. Code that reads resp["EntityDetails"] and resp["Errors"] to triage results sees an exception instead, so every well-formed id batched alongside one bad id is lost and must be retried individually. Worse, the client cannot distinguish "this one id is malformed" from "the whole call was malformed", and the ValidationException/ResourceNotFoundException split AWS exposes per item is erased — callers that branch on ResourceNotFoundException to create-on-miss will never see it.

Fix: the BatchDescribeEntities handler and its input-validation layer. EntityId pattern/length checking must move out of the request-level validator (which should keep validating only EntityRequestList itself — required, @length min 1 max 20 — and Catalog) and into the per-item loop, which should, for each request item, either add an EntityDetails entry, or add an Errors entry keyed by the submitted EntityId with ErrorCode "ValidationException" and the pattern message for a malformed id, or ErrorCode "ResourceNotFoundException" and the does-not-exist message for a well-formed unknown id, and return HTTP 200 regardless.

Traces: marketplace-catalog.batch-describe-entities-invalid-entity-id-pattern-rejected (single malformed id must yield a 200 with one Errors entry), marketplace-catalog.batch-describe-entities-partial-errors (mixed batch must yield a 200 with two differently-classified Errors entries and neither id in EntityDetails).

## Evidence
Expected (AWS, recorded): HTTP 200. Response body: EntityDetails contains neither id; Errors = { "bad entity id!": { ErrorCode: "ValidationException", ErrorMessage: "Requested entity id 'bad entity id!' is invalid. It should match with ^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$." }, "<well-formed-missing-id>": { ErrorCode: "ResourceNotFoundException", ErrorMessage: "Requested entity '<well-formed-missing-id>' does not exist." } }. No client-side exception.

Actual (emulator): a modeled top-level error is returned (ValidationException, modeled httpError 422) and botocore raises:
  botocore.errorfactory.ValidationException: An error occurred (ValidationException) when calling the BatchDescribeEntities operation: [Requested entity id 'bad entity id!' is invalid. It should match with ^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$.]
This occurs for both the single-malformed-id batch and the two-item mixed batch, so Errors/EntityDetails are never observable and the ResourceNotFoundException classification for the well-formed missing id is never produced.

Smithy evidence: BatchDescribeEntitiesResponse { EntityDetails: EntityDetails, Errors: Errors }; Errors is map<EntityId, BatchDescribeErrorDetail>; EntityRequest$EntityId has @length(1,255) and @pattern("^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$"); operation http = POST /BatchDescribeEntities, success code 200; modeled errors AccessDeniedException(403), InternalServiceException(500), ThrottlingException(429), ValidationException(422).

## Steps to Reproduce
1. Point a botocore/boto3 client at the emulator: mp = client("marketplace-catalog", region_name="us-east-1").
2. Single malformed id:
   mp.batch_describe_entities(EntityRequestList=[{"Catalog": "AWSMarketplace", "EntityId": "bad entity id!"}])
   Expect a 200 whose Errors["bad entity id!"] is {ErrorCode: "ValidationException", ErrorMessage: "Requested entity id 'bad entity id!' is invalid. It should match with ^[a-zA-Z0-9][.a-zA-Z0-9/-]+[a-zA-Z0-9]$."}. Observed: botocore raises ValidationException with that text as a request-level error.
3. Mixed batch (pick any well-formed id that does not exist, e.g. "prod-<unique>"):
   mp.batch_describe_entities(EntityRequestList=[{"Catalog": "AWSMarketplace", "EntityId": "prod-<unique>"}, {"Catalog": "AWSMarketplace", "EntityId": "bad entity id!"}])
   Expect a 200 where neither id appears in EntityDetails, Errors["prod-<unique>"] is ResourceNotFoundException with "Requested entity 'prod-<unique>' does not exist." and Errors["bad entity id!"] is ValidationException with the pattern message. Observed: the same request-level ValidationException, so the well-formed item is discarded too.
4. Replay: marketplace-catalog.batch-describe-entities-invalid-entity-id-pattern-rejected and marketplace-catalog.batch-describe-entities-partial-errors.
