Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agent-runtime.list-flow-executions-lists-each-started-execution-once bedrock-agent-runtime.list-flow-executions-page-size-past-maximum-rejected bedrock-agent-runtime.list-flow-executions-pages-each-execution-once bedrock-agent-runtime.stop-flow-execution-after-success-rejected
Issue-Shape-Id: com.amazonaws.bedrockagentruntime#AmazonBedrockAgentRunTimeService
Issue-Key: bedrock-agent-runtime|ListFlowExecutions|NotImplemented
Issue-Commit: 461e190cfbed2a60f922688bafee74a0fd88eec8

# Implement bedrock-agent-runtime ListFlowExecutions: unimplemented scaffold stub

> _Note: this issue was identified against the code base at commit `461e190cfbed2a60f922688bafee74a0fd88eec8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListFlowExecutions

## Description
`ListFlowExecutions` is an unmodified scaffold stub, so it answers HTTP 501 and persists nothing. Implement it in `services/service-com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice/src/ops/list_flow_executions.rs`: replace the `Err(crate::scaffolded::Scaffolded::not_implemented(..))` with a real handler that reads and writes the service's state, then DELETE that file's `//! SCAFFOLDED, NOT IMPLEMENTED:` header line.

That header line is the stub census — the one record of which operations are still scaffolds. Deleting it without implementing the handler, or leaving it in place on a handler you did implement, corrupts that record rather than closing this issue. A stub's 501 is also CORRECT for a stub: this issue asks you to implement the operation, never to change the error it returns while unimplemented.

4 recorded unit(s) fail on their `ListFlowExecutions` call, so each one unblocks only when `ListFlowExecutions` works: `bedrock-agent-runtime.list-flow-executions-lists-each-started-execution-once`, `bedrock-agent-runtime.list-flow-executions-page-size-past-maximum-rejected`, `bedrock-agent-runtime.list-flow-executions-pages-each-execution-once`, `bedrock-agent-runtime.stop-flow-execution-after-success-rejected`.

## Evidence
The handler carries the scaffold marker `//! SCAFFOLDED, NOT IMPLEMENTED:` at the top of `services/service-com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice/src/ops/list_flow_executions.rs`. Replaying the corpus, the emulator refused the `ListFlowExecutions` call: File "context.py", line 123, in wrapper
    return func(*args, **kwargs)
           ^^^^^^^^^^^^^^^^^^^^^
  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
botocore.exceptions.ClientError: An error occurred (NotImplemented) when calling the ListFlowExecutions operation: operation ListFlowExecutions is scaffolded but not implemented in this emulator

## Steps to Reproduce
Boot the bedrock-agent-runtime emulator
Call ListFlowExecutions and observe HTTP 501 with no state persisted
Replay any of the blocked units above and observe it fail on that refusal

## Resolution

`ListFlowExecutions` was already implemented when this was picked up (the handler carries no
`//! SCAFFOLDED, NOT IMPLEMENTED:` line and composes its page from `crate::state::flow_execution`),
and three of the four units above passed; the fourth failed later in the same operation, on the
page size the listing accepts. `services/service-com-amazonaws-bedrockagentruntime-amazonbedrockagentruntimeservice/src/ops/list_flow_executions.rs`
now refuses a `maxResults` above the maximum this listing serves with the modelled
`ValidationException` (400), stated in the range clause and counting envelope the boundary
validator words a value past a maximum in, before any store is read; `tests/all/flow_execution_listing_page_size.rs`
pins that over a table of page sizes spanning both that maximum and the bounds the model
publishes for the member. All four units now replay green.

### Build notes (Cargo.lock)

Two repairs were needed for the workspace to build at all, neither of which adds a crate, a
source or a capability:

* `cargo` refused the lockfile outright — `package
  service-com-amazonaws-credentialbrokercontrol-awstesseracontrolplane is specified twice in the
  lockfile`, where it appeared eight times byte-identically. The duplicate records are removed and
  exactly one remains, for the workspace member the root manifest still declares.
* the lockfile had drifted off the pin its own manifest declares: `malachite-bigint` is pinned
  `=0.12.0` by `services/python-guest-substrate/Cargo.toml` (see the comment on that line for why
  — the 0.15 line declares a `rust-version` ahead of this toolchain), while the lockfile held
  `pymath`'s edge at 0.15.0, which does not compile here. The edge is pinned back to the release
  that manifest names, as the comment there prescribes; the only other movement that re-resolution
  produces is `prost-derive`'s iterator-adaptor edge settling on the `itertools` release already
  in the tree, which that comment also records.
