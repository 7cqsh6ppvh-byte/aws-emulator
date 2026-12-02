Issue-Source: trace-sweep-divergence
Issue-Trace: cloudformation-kbdeps-delete-kb-stack-before-unimporting
Issue-Step: task#17
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudformation-kbdeps-delete-kb-stack-before-unimporting
Issue-Shape-Id: com.amazonaws.cloudformation#CloudFormation
Issue-Key: cloudformation|DescribeStacks|2xx->2xx|$.DescribeStacksResponse.DescribeStacksResult.Stacks.member.Outputs
Issue-Commit: 8e45a83099244f89486c9022853d7ce0ebe864f3

# DescribeStacks omits the Stack.Outputs member entirely for a settled stack that declares Outputs with Export names

> _Note: this issue was identified against the code base at commit `8e45a83099244f89486c9022853d7ce0ebe864f3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStacks

## Description
Cause 1 of 1: DescribeStacks serializes a settled stack without any Outputs element at all, so the stack's declared outputs (and their exports) are unreadable.

AWS: Smithy (services/service-com-amazonaws-cloudformation-cloudformation): DescribeStacks returns DescribeStacksOutput.Stacks of com.amazonaws.cloudformation#Stack; Stack.Outputs targets the list shape `Outputs` of `Output` ("A list of output structures."), and Output carries OutputKey, OutputValue, Description and ExportName. For a stack whose template declares an Outputs section, AWS returns one Output member per declared output, with OutputKey = the declared logical output name, OutputValue = the resolved value of that output's Value expression (the physical id / attribute the output references), and ExportName = the declared Export.Name when the output declares one. In the recording the two declared knowledge-base outputs come back as a two-member Outputs list, each with OutputKey, a resolved OutputValue and the ExportName the template declared (the export names in the recording are the stack name joined to the output key by '-'; the stack name, output keys and the knowledge-base ids are per-run values from the request and from state, not part of the requirement — the requirement is that one Output member per declared output is present and that OutputKey/OutputValue/ExportName are populated).

Emulator: the Stacks.member in the DescribeStacks response has NO Outputs member at all. Status is 200 in both cases, so the divergence is purely the missing element: replay reports `$.DescribeStacksResponse.DescribeStacksResult.Stacks.member.Outputs: missing (expected {'member': [{'OutputKey': ..., 'OutputValue': ..., 'ExportName': ...}, {...}]}, got None)`. This is not the already-known "Outputs rows carry no OutputValue" family (for example open issue 20261107T085452Z-cloudformation-8-net-new-behavioral-causes-stack-outputs.md, and the per-service variants such as 20261122T232606Z-cloudformation-docdb-dynamodb-ecs-elbv2-firehose-lambda-rds-f1eb40.md): here the Outputs container itself is absent, and the replay reports this cluster as owned by no open issue.

Why: a client that reads a stack's outputs — the normal way to obtain the physical identifiers a stack publishes, and the way CloudFormation itself resolves Fn::ImportValue against exported outputs — gets nothing back. AWS SDKs surface Stack.outputs() as an empty list rather than raising, so the caller cannot distinguish "stack publishes no outputs" from "the emulator dropped them", and any workflow that chains off a published output (or an export the stack is supposed to own) silently fails or operates on a null identifier. Exports declared by the stack are also unobservable through this read path.

Fix: the DescribeStacks handler/serializer in the cloudformation service crate, plus the stack state it reads — the stored stack's resolved outputs must be projected into Stack.Outputs (one Output per declared template output, with OutputKey, the resolved OutputValue, the declared Description, and ExportName when Export.Name is declared) instead of being omitted from the serialized stack.

Traces: cloudformation-kbdeps-delete-kb-stack-before-unimporting#task#17 (one affected step in the cluster).

## Evidence
Fixture cloudformation-kbdeps-delete-kb-stack-before-unimporting, step task#17, operation DescribeStacks, verdict mismatch.
Expected status 200 / actual status 200 — the status matches; the body diverges.
Replay detail, verbatim:
  $.DescribeStacksResponse.DescribeStacksResult.Stacks.member.Outputs: missing (expected {'member': [{'OutputKey': 'EscalationWriteupsKBKnowledgeBaseId', 'OutputValue': 'EKBID00001', 'ExportName': 'sim2real-probe-kbdeps-kb-d651cff2-EscalationWriteupsKBKnowledgeBaseId'}, {'OutputKey': 'MetadataKBKnowledgeBaseId', 'OutputValue': 'MKBID00001', 'ExportName': 'sim2real-probe-kbdeps-kb-d651cff2-MetadataKBKnowledgeBaseId'}]}, got None)
Expected (AWS, per the recording and per the Smithy model): Stacks.member.Outputs present, one Output per declared template output, each with OutputKey, a resolved OutputValue, and ExportName where the template declares Export.Name. The literal names, ids and export strings above are that run's values filling the template, not requirements.
Actual (emulator): Stacks.member contains no Outputs element whatsoever (None).
Model citation: com.amazonaws.cloudformation#Stack member `Outputs` -> list `Outputs` of `Output`; `Output` members OutputKey, OutputValue, Description, ExportName.
Cluster: divergence_key service=cloudformation|DescribeStacks|status=200->200|keys=$.DescribeStacksResponse.DescribeStacksResult.Stacks.member.Outputs; affected_count 1; stub_path empty; owned_by empty (net-new).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus).
2. Replay fixture `cloudformation-kbdeps-delete-kb-stack-before-unimporting` up to step `task#17`: the scenario creates a CloudFormation stack whose template declares two Outputs, each with an Export name, backed by knowledge-base resources, and then calls DescribeStacks on that stack.
3. Inspect the DescribeStacks response body for that stack: DescribeStacksResponse.DescribeStacksResult.Stacks.member has no Outputs element.
4. AWS returns Stacks.member.Outputs with one Output entry per declared output, each carrying OutputKey, the resolved OutputValue and the declared ExportName.
5. Re-replay `cloudformation-kbdeps-delete-kb-stack-before-unimporting#task#17` to confirm a fix.
