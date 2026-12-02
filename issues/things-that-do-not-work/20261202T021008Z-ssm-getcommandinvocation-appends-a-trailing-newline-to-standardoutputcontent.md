Issue-Source: trace-sweep-divergence
Issue-Trace: s3files-nfs-mount-write-lands-in-bucket
Issue-Step: task#29
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3files-nfs-mount-write-lands-in-bucket
Issue-Shape-Id: com.amazonaws.s3files#S3Files
Issue-Key: ssm|GetCommandInvocation|2xx->2xx|$.StandardOutputContent
Issue-Commit: 814223794590206ce66cb4d1a202b821479f5785

# ssm GetCommandInvocation appends a trailing newline to StandardOutputContent, so the reported stdout is not the bytes the plugin wrote

> _Note: this issue was identified against the code base at commit `814223794590206ce66cb4d1a202b821479f5785`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetCommandInvocation

## Description
One net-new wire divergence cluster, from fixture s3files-nfs-mount-write-lands-in-bucket step task#29 (service 'ssm', operation GetCommandInvocation). The emulator is serving (emulator_up=true, bootstrap_signal=false, emulator_detail '/__admin/health answered 200 and the :37515 data listener accepts', 77/79 steps passed), so this is a fidelity divergence and not a bootstrap gap. The cluster carries NO stub_path and an EMPTY owned_by, so no open issue carries this replay key; it is filed here.

Cause 1 of 1: GetCommandInvocation reports a terminal invocation's StandardOutputContent with an extra trailing newline ('\n') that the plugin's stdout did not contain, so the reported output is not byte-equal to what the command wrote.

AWS: Smithy com.amazonaws.ssm#GetCommandInvocation (services/service-com-amazonaws-ssm-amazonssm/smithy-model/com-amazonaws-ssm-amazonssm.json) -> output member StandardOutputContent, target StandardOutputContent with @length min 0 max 24000, documented as 'The first 24,000 characters written by the plugin to stdout. If the command hasn't finished running, if ExecutionStatus is neither Succeeded nor Failed, then this string is empty.' The contract is therefore a verbatim prefix of the plugin's stdout: AWS copies the captured bytes and truncates at 24,000 characters, it does not normalise, pad or line-terminate them. A command whose stdout ends without a newline is reported without a newline. In the recording the in-guest step reads back the file written through the s3files mount and its stdout is exactly the payload with no terminating newline; the general requirement is byte equality with the captured stdout (the concrete payload text in the recording is a per-run value filling that template, not part of it). HTTP status 200 and the rest of the result (Status, ResponseCode, PluginName, timestamps) matched on this step.

Emulator: the same GetCommandInvocation answers HTTP 200 but $.StandardOutputContent carries one extra character: replay reports value_mismatch, expected 'sim2real-s3files-wire-payload', got 'sim2real-s3files-wire-payload\n'. The divergence is a single appended '\n'; nothing else in the body diverges. That the trailing newline is introduced by the output-capture path rather than by the data itself is pinned by the next step of the same fixture: s3 GetObject for the key written through the mount returns a body that matches the recorded payload exactly (the body key '$' is NOT among that step's diverging keys), so the file on the mount does not end with a newline while the invocation's reported stdout does.

Why: StandardOutputContent is the only channel through which a client sees what ran inside a managed node, and automation consumes it as data — comparing it to an expected value, hashing it, parsing it as JSON/CSV, or using it as the exact contents of a file or a token. An emulator that silently line-terminates the capture breaks every exact comparison and every parse that is whitespace-sensitive, and it makes a round-trip check ('write X through the mount, read it back, assert stdout == X') fail against the emulator while passing against AWS — the worst kind of divergence, because the payload itself was correct.

Fix: the SSM Run Command output-capture and GetCommandInvocation projection path — the stdout/stderr capture must store the plugin's bytes verbatim (newline-terminated only if the command emitted one) and the handler must project that stored value, truncated to the modelled 24,000-character maximum, with no added separator. The same rule applies to StandardErrorContent (@length max 8000).

Related open issues that do NOT carry this cluster's replay key (replay reports owned_by EMPTY for this step): 20261114T200121Z-ec2-elbv2-ssm-getcommandinvocation-reports-status-success-with.md (behavioral, an AWS-RunShellScript script that terminates Success with an EMPTY StandardOutputContent) and 20261123T134708Z-efs-2-net-new-causes-the-two-node.md describe output that is missing or produced by a failed invocation; here the invocation succeeds and the output is present and correct apart from the appended newline, which is a different defect in the same member. 20261121T075817Z-s3-the-s3files-mount-write-through-never-materialises.md records the downstream s3 leg of this fixture and names the earlier ssm failures as owned elsewhere; those earlier ssm failures (Status 'Failed', ResponseCode 127) no longer reproduce.

Traces: s3files-nfs-mount-write-lands-in-bucket#task#29.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 3 fixtures replayed, 79 steps total, 77 passed, 2 mismatched, 0 blocked, 0 errored, 2 divergence clusters, score 97.5%. emulator_up=true, bootstrap_signal=false, emulator_detail '/__admin/health answered 200 and the :37515 data listener accepts'. Service token 'ssm' is bootstrapped (get_bootstrap_status lists service-com-amazonaws-ssm-amazonssm; 'pending' holds only assurance and context).

[mismatch] s3files-nfs-mount-write-lands-in-bucket#task#29 GetCommandInvocation — expected HTTP 200, got HTTP 200.
  divergence_key: service=ssm|GetCommandInvocation|status=200->200|keys=$.StandardOutputContent
  stub_path: (empty)   owned_by: (empty)   affected_count: 1   affected: s3files-nfs-mount-write-lands-in-bucket#task#29
  detail: $.StandardOutputContent: value_mismatch (expected 'sim2real-s3files-wire-payload', got 'sim2real-s3files-wire-payload\n')

  Expected (recorded AWS): StandardOutputContent is exactly the bytes the plugin wrote to stdout, with no trailing newline.
  Actual (emulator): the same string with a '\n' appended.
  Anatomy: the FIXED requirement is byte equality with the captured stdout (and the modelled 24,000-character truncation); the payload text itself is a per-run value from the recording and is not part of the requirement. The divergence is not a per-run value difference — it is one extra character the emulator adds to every capture.

  Corroboration from the same fixture: step task#30 (s3 GetObject for the key written through the mount) has body key '$' ABSENT from its diverging keys, i.e. the stored object body equals the recorded payload with no trailing newline. The newline therefore originates in the SSM capture path.

Model consulted: smithy_query query=operation operation=GetCommandInvocation and query=doc shape=GetCommandInvocationResult member=StandardOutputContent on services/service-com-amazonaws-ssm-amazonssm/smithy-model/com-amazonaws-ssm-amazonssm.json — StandardOutputContent @length min 0 max 24000, 'The first 24,000 characters written by the plugin to stdout'; StandardErrorContent @length min 0 max 8000; errors InvalidCommandId / InvalidInstanceId / InvalidPluginName / InvocationDoesNotExist (client, 400) and InternalServerError (500).

## Steps to Reproduce
1. git_clone the repo and boot the emulator built from that checkout.
2. Replay wire trace set simparity-wire-aws-v1, fixture s3files-nfs-mount-write-lands-in-bucket; step task#29 (GetCommandInvocation) diverges on $.StandardOutputContent only.
3. Shorter repro:
   a. Bring up a managed node that SSM reports Online.
   b. ssm SendCommand(DocumentName='AWS-RunShellScript', InstanceIds=[<id>], Parameters={'commands': ['printf %s hello']}) — a command whose stdout deliberately ends WITHOUT a newline (equivalently `cat` of a file with no final newline, as this fixture does after writing through the s3files mount).
   c. Poll ssm GetCommandInvocation(CommandId, InstanceId) to a terminal Status.
   d. Observe StandardOutputContent == 'hello\n' where AWS reports 'hello'. Compare with the recorded payload round trip: the object the same flow wrote has no trailing newline, so the newline is added by the capture, not by the data.
4. Re-replay s3files-nfs-mount-write-lands-in-bucket#task#29 after the capture path preserves the plugin's bytes verbatim.
