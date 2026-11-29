Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-microvms-run-suspend-resume-terminate-microvm
Issue-Step: task#7
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-microvms-run-suspend-resume-terminate-microvm
Issue-Shape-Id: com.amazonaws.lambdamicrovms#LambdaMicrovms
Issue-Key: lambda-microvms|RunMicrovm|2xx->2xx|$.microvmId
Issue-Commit: 126b773721e3b56e1f1b8b765fcdcac75db07ca9

# lambda-microvms RunMicrovm mints microvmId in a form AWS does not serve

> _Note: this issue was identified against the code base at commit `126b773721e3b56e1f1b8b765fcdcac75db07ca9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunMicrovm

## Description
One cause. The `microvmId` RunMicrovm hands back does not satisfy the corpus's shaped expectation for that member, while every other member of the same 200 response matches.

AWS: Smithy RunMicrovmResponse$microvmId is @required, target MicrovmIdentifier, @length 1..256, with NO @pattern — the model fixes nothing about the handle's form, so this is recorded behavior only: the recorded 200 carries a `microvmId` whose form the fixture asserts as a SHAPE (the replay prints the recorded value as '<shaped-not-asserted>' because the literal id is environment-specific), and the emulator's value fails that shape assertion. Every other member of the recorded response — state, endpoint, imageArn, imageVersion, maximumDurationInSeconds, startedAt — matched, and the status is 200 on both sides, so no status, error code or error message is involved.
Emulator: mints the handle as the literal prefix `mvm-` followed by one unbroken run of exactly 17 lowercase hexadecimal digits (e.g. `mvm-a5dff0b878d561cc9`). That width and form are chosen by ANALOGY with the EC2 long-format instance id rather than from a recorded lambda-microvms response (see the citation under Traces), while every other identity this service mints (image id, build id) is drawn in the hyphenated 8-4-4-4-12 UUID form the recordings carry. Hypothesis: the recorded `microvmId` is in that UUID-bearing form rather than the 17-hex EC2 form, so the fix is to mint the handle in the form the recorded RunMicrovm responses carry (prefix included or excluded exactly as recorded) and to keep it stable for the MicroVM's life, since the surrounding steps of the fixture address the same MicroVM by the value this step returns. Second reading, also a Hypothesis, if the recorded form turns out to be the 17-hex one: this step is a retry of an earlier RunMicrovm in the same fixture carrying the same @idempotencyToken `clientToken`, and the recording replays the MicroVM that token already minted while the emulator minted a second one — in that case the defect is in the clientToken replay lookup (a replay whose minted MicroVM the handler can no longer resolve mints a fresh id instead of replaying). Whichever reading holds, the required behavior is: the value this operation returns for `microvmId` must have the form AWS serves, and a retried `clientToken` must return the handle it first minted.
Why: `microvmId` is the handle a client stores, validates and re-sends as a URI path label to GetMicrovm/SuspendMicrovm/ResumeMicrovm/TerminateMicrovm and as a MicrovmIdentifier elsewhere. A client that validates the handle's form before re-sending it (or keys a fixed-width column on it) rejects or truncates a handle of the wrong shape, and a client relying on `clientToken` idempotency leaks a second MicroVM per retry.
Fix: RunMicrovm's handler and the identifier mint in this service's state (the microvmId prefix and token-width constants, and the clientToken replay lookup the handler consults before minting).
Traces: fixture lambda-microvms-run-suspend-resume-terminate-microvm, step task#7 (the only diverging step of that fixture; the later steps of the fixture that echo the same handle pass because they are consistent with whatever this step returned). Emulator source, for citation only: services/service-com-amazonaws-lambdamicrovms-lambdamicrovms/src/state.rs:2047-2059 (MICROVM_ID_PREFIX = "mvm-", MINTED_TOKEN_WIDTH = 17, documented as the EC2 `i-` long-format analogy) and state.rs:2771-2788 (next_microvm_id); services/service-com-amazonaws-lambdamicrovms-lambdamicrovms/src/ops/run_microvm.rs:222-225 and 578-590 (the clientToken replay path), run_microvm.rs:370 (the mint).

## Evidence
Replay of trace set simparity-wire-aws-v1 (score 91.3%, 9/104 steps diverged) reports one mismatch cluster for RunMicrovm on service lambda-microvms:
  fixture lambda-microvms-run-suspend-resume-terminate-microvm, step task#7, verdict mismatch, expected_status 200, actual_status 200,
  detail: "$.microvmId: value_mismatch (expected '<shaped-not-asserted>', got 'mvm-a5dff0b878d561cc9')",
  divergence_key: "service=lambda-microvms|RunMicrovm|status=200->200|keys=$.microvmId".

$.microvmId is the ONLY diverging key: the status, the MicroVM state, the endpoint, imageArn, imageVersion, maximumDurationInSeconds and startedAt of the same response all matched. The recorded id itself is environment-specific and is not the requirement — the requirement is the FORM of the handle (fixed text: the kind prefix, if any; variable part: the drawn token) and its stability across the MicroVM's lifecycle; the literal `mvm-a5dff0b878d561cc9` is quoted only as the emulator value that failed the shape assertion. 'mvm-' + 17 lowercase hex digits is what the emulator mints on every run.

## Steps to Reproduce
1. Boot the emulator and replay fixture lambda-microvms-run-suspend-resume-terminate-microvm of trace set simparity-wire-aws-v1 (replay_wire_corpus); step task#7 reports the $.microvmId mismatch at HTTP 200.
2. By hand: create a MicroVM image, wait for it to reach an ACTIVE version, then POST /2025-09-09/microvms with that imageIdentifier. Inspect `microvmId` in the 200 body: the emulator always answers `mvm-` + 17 lowercase hex digits.
3. Re-send the identical POST with the SAME clientToken used by an earlier run in the same session and compare `microvmId` with the first response: it must be the handle the token first minted.
