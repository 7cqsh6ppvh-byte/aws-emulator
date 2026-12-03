Issue-Source: trace-sweep-divergence
Issue-Trace: cloudfront-function-js-1-empty-comment-publish-live-and-development-etags-and-not-found
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudfront-function-js-1-empty-comment-publish-live-and-development-etags-and-not-found cloudfront-icc-reference-invalidation-settles-completed
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront|DescribeFunction|2xx->2xx|$.FunctionSummary.Status
Issue-Key: cloudfront|GetDistribution|2xx->2xx|$.Distribution.InProgressInvalidationBatches
Issue-Commit: c8d8a2c644c78aaf475a145037951b89bf0d95b6

# CloudFront function publish and invalidation completion never update resource status

> _Note: this issue was identified against the code base at commit `c8d8a2c644c78aaf475a145037951b89bf0d95b6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeFunction

## Description
TWO net-new wire causes, one shared fault: after a mutation completes, the emulator does not advance the state the resource reports, so a client polling for the post-mutation state never reaches it. Both clusters are reported unowned (owned_by empty, stub_path empty). No open issue carries either replay key; the open 20261112T180518Z-cloudfront-events-3-net-new-causes-createinvalidation-performs.md concerns CreateInvalidation's authorization, not the distribution's in-progress batch count. TWO causes must be closed before submitting.

Cause 1 of 2: after PublishFunction succeeds, DescribeFunction keeps reporting the function's Status as 'UNPUBLISHED' instead of 'UNASSOCIATED', and it never changes - the fixture's poll gives up after 30 attempts.
AWS: Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json): PublishFunction is POST /2020-05-31/function/{Name}/publish, success code 200, input Name @required @httpLabel (@pattern ^[a-zA-Z0-9-_]{1,64}$) and IfMatch @required on the If-Match header, output FunctionSummary as @httpPayload. DescribeFunction is GET /2020-05-31/function/{Name}/describe, code 200, with an optional Stage query parameter and FunctionSummary as the @httpPayload. FunctionSummary.Status is a plain string documented "The status of the CloudFront function." with no enum, so the value set is recorded behavior only: the recording shows that once a function has been published to the LIVE stage and is associated with no distribution, AWS reports Status 'UNASSOCIATED'; 'UNPUBLISHED' is the pre-publish state, and a function attached to a distribution reports 'ASSOCIATED'.
Emulator: answers 200 and serializes the member, but $.FunctionSummary.Status stays 'UNPUBLISHED' after the publish, and re-reading it 30 times never yields 'UNASSOCIATED' - the publish does not transition the stored function record (or the LIVE-stage read projects the DEVELOPMENT record's status).
Why: Status is how a client learns a publish took effect and whether a function may safely be deleted or re-associated. Stuck at 'UNPUBLISHED', every publish-then-wait workflow polls to its own deadline and then fails or retries the publish forever, association tooling believes the LIVE stage has no publishable code, and teardown that refuses to delete a function it believes unpublished never runs. The status value itself is a requirement (fixed token), not a per-run value.
Fix: the PublishFunction handler's state transition on the function record plus the Stage-aware DescribeFunction read projection - publishing must move the LIVE stage's status to 'UNASSOCIATED' (and to 'ASSOCIATED' while a distribution references it), with 'UNPUBLISHED' reserved for a function that has never been published.
Traces: cloudfront-function-js-1-empty-comment-publish-live-and-development-etags-and-not-found#task#7.

Cause 2 of 2: once an invalidation has settled to Completed, GetDistribution still reports InProgressInvalidationBatches as 1 instead of 0.
AWS: Smithy: CreateInvalidation is POST /2020-05-31/distribution/{DistributionId}/invalidation, success code 201; GetInvalidation is GET /2020-05-31/distribution/{DistributionId}/invalidation/{Id}, code 200; GetDistribution is GET /2020-05-31/distribution/{Id}, code 200 with Distribution as the @httpPayload. Distribution.InProgressInvalidationBatches is a @required integer documented "The number of invalidation batches currently in progress." The count therefore tracks only batches still in progress: the recording creates an invalidation, observes it settle to Completed, and AWS then reports InProgressInvalidationBatches 0 at $.Distribution.InProgressInvalidationBatches.
Emulator: answers 200 with that member '1' after the invalidation has reached its terminal state - the counter is incremented on create and never decremented when the batch completes.
Why: the counter is the documented way to know whether a distribution has outstanding invalidation work and to stay under the in-progress invalidation limit (AWS refuses further requests with TooManyInvalidationsInProgress). A count that never returns to zero makes any 'wait until all invalidations have drained' gate hang forever and makes a client's own limit accounting wrong for the lifetime of the distribution, while the invalidation it refers to is already Completed.
Fix: the invalidation state machine's completion transition and the Distribution read projection in the cloudfront distribution/invalidation component - decrement (or recompute from the stored invalidations whose Status is not Completed) so InProgressInvalidationBatches counts only non-terminal batches.
Traces: cloudfront-icc-reference-invalidation-settles-completed#task#3.

The function name, distribution id, invalidation id and ETags in the fixtures are per-run values and are not requirements; the requirements are the status token a published function reports and that the in-progress batch count returns to 0 once no batch is in progress.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true (/__admin/health 200, data listener accepts), 205 fixtures replayed, 1442 steps, 1369 passed, 73 mismatched, 59 diverged steps, 31 divergence clusters (all cloudfront), score 94.9%. Both clusters below are reported with stub_path empty and owned_by empty.

Cause 1 - fixture cloudfront-function-js-1-empty-comment-publish-live-and-development-etags-and-not-found, step task#7, DescribeFunction (200 -> 200; 1 affected step):
  detail: $.FunctionSummary.Status: value_mismatch (expected 'UNASSOCIATED', got 'UNPUBLISHED')
          $.FunctionSummary.Status: poll: not in ['UNASSOCIATED'] after 30 attempt(s) (expected 'UNASSOCIATED', got 'UNPUBLISHED')
  divergence_key: service=cloudfront|DescribeFunction|status=200->200|keys=$.FunctionSummary.Status
  The step is a polling read, so the value is not merely late: 30 consecutive reads after a successful PublishFunction all answer 'UNPUBLISHED'.

Cause 2 - fixture cloudfront-icc-reference-invalidation-settles-completed, step task#3, GetDistribution (200 -> 200; 1 affected step):
  detail: $.Distribution.InProgressInvalidationBatches: value_mismatch (expected '0', got '1')
  divergence_key: service=cloudfront|GetDistribution|status=200->200|keys=$.Distribution.InProgressInvalidationBatches
  The preceding step of the same fixture observes the invalidation reaching Completed, so no batch is in progress when this read is taken.

Model evidence (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json):
  PublishFunction - POST /2020-05-31/function/{Name}/publish, code 200, output FunctionSummary @httpPayload; errors InvalidArgument(400), InvalidIfMatchVersion(400), NoSuchFunctionExists(404), PreconditionFailed(412), UnsupportedOperation(400).
  DescribeFunction - GET /2020-05-31/function/{Name}/describe, code 200, optional Stage @httpQuery, output FunctionSummary @httpPayload; FunctionSummary.Status is a plain string, doc "The status of the CloudFront function." (no enum - the token set is recorded behavior).
  GetDistribution - GET /2020-05-31/distribution/{Id}, code 200; Distribution.InProgressInvalidationBatches @required integer, doc "The number of invalidation batches currently in progress."
  CreateInvalidation - POST /2020-05-31/distribution/{DistributionId}/invalidation, code 201; errors include TooManyInvalidationsInProgress(400), which is the limit the counter feeds.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout; replay the wire corpus with replay_wire_corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture cloudfront-function-js-1-empty-comment-publish-live-and-development-etags-and-not-found to step task#7. By hand: CreateFunction, then POST /2020-05-31/function/{Name}/publish with If-Match set to the function's current ETag, then GET /2020-05-31/function/{Name}/describe?Stage=LIVE. Expected $.FunctionSummary.Status 'UNASSOCIATED'; observed 'UNPUBLISHED', unchanged across 30 polls.
3. Positive controls for cause 1: before the publish, DescribeFunction must report 'UNPUBLISHED'; while a distribution's cache behaviour references the published function, it must report 'ASSOCIATED'.
4. Cause 2: replay fixture cloudfront-icc-reference-invalidation-settles-completed to step task#3. By hand: POST /2020-05-31/distribution/{DistributionId}/invalidation, poll GET /2020-05-31/distribution/{DistributionId}/invalidation/{Id} until Status is Completed, then GET /2020-05-31/distribution/{DistributionId}. Expected $.Distribution.InProgressInvalidationBatches 0; observed 1.
5. Positive control for cause 2: immediately after the create and before the batch completes, the same member must report the number of batches still in progress (1), so the fix must decrement on completion rather than always report 0.
6. Confirm the modeled contract with smithy_query(query='operation', operation='PublishFunction,DescribeFunction,GetDistribution,CreateInvalidation', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json') and smithy_query(query='shape', shape='FunctionSummary,Distribution').
7. Re-replay both steps (cloudfront-function-js-1-empty-comment-publish-live-and-development-etags-and-not-found#task#7 and cloudfront-icc-reference-invalidation-settles-completed#task#3); both causes must close before submitting.
