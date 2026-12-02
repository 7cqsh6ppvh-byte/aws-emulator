Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: resiliencehub.grouping-task-for-deleted-app-rejected resiliencehub.grouping-task-on-deleted-app-rejected resiliencehub.grouping-task-restart-accepted-and-mints-new-after-end
Issue-Shape-Id: com.amazonaws.resiliencehub#AwsResilienceHub
Issue-Key: resiliencehub|ListResourceGroupingRecommendations|NotImplemented
Issue-Commit: f40b95bd3f95b77748cc4c6cd5225607495eebb7

# Implement resiliencehub ListResourceGroupingRecommendations: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `f40b95bd3f95b77748cc4c6cd5225607495eebb7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListResourceGroupingRecommendations

## Description
`ListResourceGroupingRecommendations` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-resiliencehub-awsresiliencehub/src/ops/list_resource_grouping_recommendations.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

3 recorded unit(s) fail on their `ListResourceGroupingRecommendations` call, so each one unblocks only when `ListResourceGroupingRecommendations` works: `resiliencehub.grouping-task-for-deleted-app-rejected`, `resiliencehub.grouping-task-on-deleted-app-rejected`, `resiliencehub.grouping-task-restart-accepted-and-mints-new-after-end`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-resiliencehub-awsresiliencehub/src/ops/list_resource_grouping_recommendations.rs`. Replaying the corpus, the emulator refused the `ListResourceGroupingRecommendations` call: File "context.py", line 123, in wrapper
    return func(*args, **kwargs)
           ^^^^^^^^^^^^^^^^^^^^^
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the ListResourceGroupingRecommendations operation: operation ListResourceGroupingRecommendations is scaffolded but not implemented in this emulator

## Steps to Reproduce
Boot the resiliencehub emulator
Call ListResourceGroupingRecommendations and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal
