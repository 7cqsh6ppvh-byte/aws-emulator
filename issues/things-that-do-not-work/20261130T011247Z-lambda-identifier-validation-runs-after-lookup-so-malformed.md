Issue-Source: trace-sweep-divergence
Issue-Trace: capacity-provider-delete-name-grammar-cells
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: capacity-provider-delete-name-grammar-cells lambda-get-durable-execution-well-formed-arn-refusals lambda-checkpoint-durable-execution-arn-qualifier-token-grammar lambda-lower-length-and-range-bounds-rejected delete-function-qualifier-length-boundary-then-version-delete lambda-list-aliases-function-version-length-bounds create-alias-function-name-length-bound-at-140 create-alias-name-length-edges-128-kept-129-and-empty-refused lambda-esm-sqs-tag-mutation-and-deletion
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|DeleteCapacityProvider|4xx->4xx|status
Issue-Key: lambda|GetDurableExecution|4xx->4xx|$.message
Issue-Key: lambda|GetDurableExecution|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: lambda|GetDurableExecution|4xx->4xx|status
Issue-Key: lambda|CheckpointDurableExecution|4xx->4xx|$.message
Issue-Key: lambda|DeleteFunction|4xx->4xx|$.message
Issue-Key: lambda|DeleteFunction|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: lambda|DeleteFunction|4xx->4xx|status
Issue-Key: lambda|ListAliases|2xx->4xx|$.Aliases
Issue-Key: lambda|ListAliases|2xx->4xx|status
Issue-Key: lambda|CreateAlias|4xx->4xx|$.Message
Issue-Key: lambda|CreateAlias|4xx->4xx|$.message
Issue-Key: lambda|GetDurableExecution|4xx->4xx|$.Message
Issue-Key: lambda|ListTags|4xx->4xx|$.Message
Issue-Related: 20261130T011247Z-lambda-refusal-messages-order-multiple-errors-and-quote.md
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# lambda identifier validation runs after lookup so malformed identifiers return not-found (9 causes)

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteCapacityProvider

## Description
Nine operations resolve the identifier in the request before they validate or classify it. The result is a refusal with the wrong HTTP status (404 where AWS returns 400 or 200) and/or a not-found message built from the emulator's internal lookup key instead of AWS's wording. The pattern is consistent: a lookup miss is reported as the outcome where AWS reports the grammar or semantic refusal it reaches first, or where AWS reports a successful empty read.

Cause 1 of 9: DeleteCapacityProvider with a name that violates the capacityProviderName grammar. AWS: 400 ValidationException -- "1 validation error detected: Value '<name>' at 'capacityProviderName' failed to satisfy constraint: Member must satisfy regular expression pattern: (arn:aws[a-zA-Z-]*:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\\d{1}:\\d{12}:capacity-provider:[a-zA-Z0-9-_]+)|[a-zA-Z0-9-_]+" (recorded behavior only; fixed text with the name echoed from the request). Emulator: 404 ResourceNotFoundException "Capacity provider not found: <name>. Check that the ARN is correct and the capacity provider exists in this Region." Why: a client branching on 400-vs-404 retries a malformed name as if the resource merely did not exist. Fix: DeleteCapacityProvider's handler -- validate capacityProviderName before the state lookup. Traces: capacity-provider-delete-name-grammar-cells#task#3.

Cause 2 of 9: GetDurableExecution with a well-formed-looking but invalid durable-execution ARN (bad region token). AWS: 400 with "Invalid durable execution arn: '<arn>'" (recorded behavior only; fixed prefix, ARN echoed from the request). Emulator: 404 ResourceNotFoundException "Durable execution not found: <arn>". Why: as cause 1 -- an unparseable ARN is reported as a missing execution. Fix: GetDurableExecution's handler -- parse and validate the ARN (region/partition/segment grammar) before the lookup. Traces: lambda-get-durable-execution-well-formed-arn-refusals#task#3.

Cause 3 of 9: CheckpointDurableExecution with a malformed checkpoint token. AWS: 400 with the fixed message "Invalid checkpoint token" (recorded behavior only; no variable parts). Emulator: 400 with "Durable execution not found: <arn>" -- right status, wrong message, and it names the execution rather than the token. Why: the client is told the execution is gone when the token it minted is the problem, so it retries a lookup instead of re-acquiring a token. Fix: CheckpointDurableExecution's token validation -- check the token grammar before resolving the execution. Traces: lambda-checkpoint-durable-execution-arn-qualifier-token-grammar#task#2 (cluster also covers #task#3 and lambda-lower-length-and-range-bounds-rejected#task#5).

Cause 4 of 9: DeleteFunction with a qualifier that names an alias. AWS: 400 with the fixed message "Deletion of aliases is not currently supported." Emulator: 404 ResourceNotFoundException "Function not found: <function-arn>:<qualifier>". Why: AWS states a semantic restriction (use DeleteAlias); the emulator says the function does not exist, which is false -- the function does exist. Fix: DeleteFunction's handler -- classify a qualifier that is not a version number before resolving it, and emit the alias-deletion refusal. Traces: delete-function-qualifier-length-boundary-then-version-delete#task#5.

Cause 5 of 9: ListAliases on a function with no aliases answers 404 instead of an empty 200. AWS: 200 with "Aliases": [] -- a list operation over an existing function returns an empty list, not a not-found. Emulator: 404 and no $.Aliases. Why: a client paginating aliases treats an empty result as a missing function and aborts. Fix: ListAliases' handler -- resolve the function, then return an empty Aliases list rather than propagating the alias-lookup miss. Traces: lambda-list-aliases-function-version-length-bounds#task#7.

Cause 6 of 9: CreateAlias' function-not-found message omits the qualifier segment. AWS: 404 with "Function not found: <function-arn>:$LATEST" -- the fixed prefix plus the resolved function ARN INCLUDING the ':$LATEST' qualifier the request resolved to. Emulator: "Function not found: <function-arn>" with the ':$LATEST' suffix dropped. Why: the message is the only place a client learns which qualified function was resolved; dropping the qualifier hides which version the call was aimed at. Fix: the not-found message template in CreateAlias' function resolution -- render the fully qualified ARN. Traces: create-alias-function-name-length-bound-at-140#task#5.

Cause 7 of 9: CreateAlias' derived-qualifier conflict message. AWS: 400 with the fixed message "The derived qualifier from the function name does not match the specified qualifier." (no variable parts). Emulator: 400 with "An alias belongs to a function and invokes the version named by 'FunctionVersion', and the qualifier '<qualifier>' in 'functionName' names a published version or an alias" -- a different, hand-written sentence. Why: a client matching the refusal text for this case does not match, and the sentence describes a different rule than the one AWS enforces. Fix: CreateAlias' qualifier-conflict refusal text. Traces: create-alias-function-name-length-bound-at-140#task#6 (cluster also covers create-alias-name-length-edges-128-kept-129-and-empty-refused#task#7).

Cause 8 of 9: GetDurableExecution reports the wrong missing resource when the function does not exist. AWS: 404 with the fixed message "Function not found" (no variable parts) -- AWS resolves the function first and names it as the missing thing. Emulator: 404 with "Durable execution not found: <function-arn>:<qualifier>/durable-execution/<name>/<id>" -- it names a composite internal lookup key. Why: a client cannot tell whether to create the function or to start an execution. Fix: GetDurableExecution's handler -- resolve the function first and emit the function-not-found message; only fall through to the execution-not-found message when the function exists. Traces: lambda-get-durable-execution-well-formed-arn-refusals#task#1.

Cause 9 of 9: ListTags on a deleted event-source mapping returns the generic not-found sentence. AWS: 404 with "Event source mapping not found: <event-source-mapping-arn>" -- fixed prefix plus the ARN from the request. Emulator: 404 with the generic "The resource you requested does not exist." Why: for a tag-listing call across several resource types, the generic sentence does not say which resource was missing, so a client cannot report or branch on it. Fix: ListTags' resource resolution -- emit the per-resource-type not-found message for an event-source-mapping ARN. Traces: lambda-esm-sqs-tag-mutation-and-deletion#task#15.

## Evidence
Cause 1 (capacity-provider-delete-name-grammar-cells#task#3, DeleteCapacityProvider): status expected 400, got 404; $.message expected the capacityProviderName pattern ValidationException, got 'Capacity provider not found: sim2real-probe-lcpg-83321cab.v2. Check that the ARN is correct and the capacity provider exists in this Region.'; x-amzn-errortype got 'ResourceNotFoundException'.

Cause 2 (lambda-get-durable-execution-well-formed-arn-refusals#task#3, GetDurableExecution): status expected 400, got 404; expected "Invalid durable execution arn: 'arn:aws:lambda:xx-fake-9:000000000000:function:ordering-fn:$LATEST/durable-execution/order-run/00000000-0000-4000-8000-000000000000'", got 'Durable execution not found: <same arn>'; x-amzn-errortype got 'ResourceNotFoundException'.

Cause 3 (lambda-checkpoint-durable-execution-arn-qualifier-token-grammar#task#2, CheckpointDurableExecution): status 400==400; expected 'Invalid checkpoint token', got 'Durable execution not found: arn:aws:lambda:us-west-2:000000000000:function:sim2real-probe-lambda-ckq-b10666c8:$LATEST.PUBLISHED/durable-execution/sim2real-run/0a1b2c3d'.

Cause 4 (delete-function-qualifier-length-boundary-then-version-delete#task#5, DeleteFunction): status expected 400, got 404; expected 'Deletion of aliases is not currently supported.', got 'Function not found: arn:aws:lambda:us-west-2:000000000000:function:sim2real-probe-lamgr-delq-8b14c98f:<64-char qualifier>'; x-amzn-errortype got 'ResourceNotFoundException'.

Cause 5 (lambda-list-aliases-function-version-length-bounds#task#7, ListAliases): status expected 200, got 404; $.Aliases missing (expected []).

Cause 6 (create-alias-function-name-length-bound-at-140#task#5, CreateAlias): status 404==404; $.Message expected 'Function not found: arn:aws:lambda:us-west-2:000000000000:function:<140-char name>:$LATEST', got the same string without ':$LATEST'.

Cause 7 (create-alias-function-name-length-bound-at-140#task#6, CreateAlias): status 400==400; expected 'The derived qualifier from the function name does not match the specified qualifier.', got "An alias belongs to a function and invokes the version named by 'FunctionVersion', and the qualifier 'qqq...' in 'functionName' names a published version or an alias".

Cause 8 (lambda-get-durable-execution-well-formed-arn-refusals#task#1, GetDurableExecution): status 404==404; $.Message expected 'Function not found', got 'Durable execution not found: arn:aws:lambda:us-west-2:000000000000:function:sim2real-probe-lambda-c6707a4d:$LATEST/durable-execution/sim2real-probe-exec-888cccd7/00000000-0000-4000-8000-000000000000'.

Cause 9 (lambda-esm-sqs-tag-mutation-and-deletion#task#15, ListTags): status 404==404; $.Message expected 'Event source mapping not found: arn:aws:lambda:us-west-2:000000000000:event-source-mapping:f95f3737-6462-4bd6-a163-594d39fa3e17', got 'The resource you requested does not exist.'

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Cause 1: fixture capacity-provider-delete-name-grammar-cells, step task#3 -- DeleteCapacityProvider with a name containing '.' (fails the name pattern).
3. Cause 2: fixture lambda-get-durable-execution-well-formed-arn-refusals, step task#3 -- GetDurableExecution with an ARN whose region token is 'xx-fake-9'.
4. Cause 3: fixture lambda-checkpoint-durable-execution-arn-qualifier-token-grammar, step task#2 -- CheckpointDurableExecution with a short/malformed checkpoint token.
5. Cause 4: fixture delete-function-qualifier-length-boundary-then-version-delete, step task#5 -- DeleteFunction on an existing function with Qualifier naming an alias.
6. Cause 5: fixture lambda-list-aliases-function-version-length-bounds, step task#7 -- ListAliases on an existing function with no aliases.
7. Causes 6-7: fixture create-alias-function-name-length-bound-at-140, steps task#5 and task#6.
8. Cause 8: fixture lambda-get-durable-execution-well-formed-arn-refusals, step task#1 -- GetDurableExecution for a function that does not exist.
9. Cause 9: fixture lambda-esm-sqs-tag-mutation-and-deletion, step task#15 -- ListTags on a deleted event-source-mapping ARN.
