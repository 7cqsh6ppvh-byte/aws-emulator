Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.image-task-and-fpga-error-semantics
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.image-task-and-fpga-error-semantics|run#4|AssertionError|assert not problems, "unexpected image/FPGA error semantics:\n" + "\n".join(problems)
Issue-Commit: 40a18db47a25beb156e41a3a88717412175f8ec1

# EC2 DeleteFpgaImage accepts a 17-hex-digit AFI id as well-formed and answers InvalidFpgaImageID.NotFound instead of InvalidFpgaImageID.Malformed

> _Note: this issue was identified against the code base at commit `40a18db47a25beb156e41a3a88717412175f8ec1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteFpgaImage

## Description
Cause 1 of 1: DeleteFpgaImage treats an AFI id written in the 17-hex-digit long-ID form as well-formed, falls through to the image lookup and refuses it as absent, where AWS rejects that id on FORMAT alone. Failing check: ec2.image-task-and-fpga-error-semantics.

AWS: Smithy (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json) declares DeleteFpgaImage with required input member FpgaImageId (target FpgaImageId), output Return, and `errors: []` — it models no errors, so the refusal contract is recorded behavior only. The recording, and the check's own empirical annotation of it ("these operations reject the id on FORMAT grounds (\".Malformed\") rather than reporting NotFound, even for a well-formed 17-hex-char id"), show that AFI ids never adopted the long-ID form: an id of the shape afi-<17 hex digits> is refused with HTTP 400, error code InvalidFpgaImageID.Malformed and the message "Image ID '<id>' is invalid." — fixed text "Image ID '" ... "' is invalid.", the single variable part being the FpgaImageId exactly as the request sent it. Only an id in the valid AFI form (afi-<8 hex digits>) passes the format gate and reaches the existence check, which refuses an unassigned one with HTTP 400, InvalidFpgaImageID.NotFound and "Image ID '<id>' not found.". The same long-ID-is-malformed rule governs the sibling probes in this check: CreateStoreImageTask and DeregisterImage with ImageId="ami-0123456789abcdef0" both answer InvalidAMIID.Malformed, and both pass today.

Emulator: DeleteFpgaImage(FpgaImageId="afi-0123456789abcdef0") is refused with error code InvalidFpgaImageID.NotFound. The format gate accepts the 17-hex long form, so the call reaches the image lookup and reports absence; Malformed is unreachable for that form.

Why: the two codes carry opposite instructions to a client. Malformed means the id itself is wrong — a caller bug, never retried, never treated as "already gone". NotFound means the id was valid and the image is no longer there, which is what makes delete idempotent. Reporting NotFound for a structurally invalid id makes a truncated, concatenated or typo'd id look like a successfully-deleted image: teardown and reconciliation code records the resource as gone and stops, and local id-validation paths that key off Malformed never flag the defect, so the bad id propagates.

Fix: the DeleteFpgaImage handler's FpgaImageId format validation, ordered ahead of the image lookup — reject any id that is not the 8-hex-digit AFI form with InvalidFpgaImageID.Malformed and the "Image ID '<id>' is invalid." message, and only let a well-formed id reach the existence check that raises InvalidFpgaImageID.NotFound; keep DryRun ordered ahead of both.

Related open issue, which does NOT own this failure: issues/things-that-do-not-work/20261120T094145Z-ec2-image-id-refusals-diverge-deletefpgaimage-misclassifies-a.md reports the complementary direction on the same handler (a well-formed afi-<8 hex> id refused as Malformed instead of NotFound). Read together, the handler's two refusal classes look inverted; this check carries a different replay key and the replay did not mark it OWNED, so it is filed here. A fixer should close both directions in one pass over that validation.

Traces: ec2.image-task-and-fpga-error-semantics.

## Evidence
From the behavioral replay (### ec2):

[mismatch] ec2.image-task-and-fpga-error-semantics
Error: File "check_ec2_image_task_and_fpga_error_semantics.py", line 70, in run
  assert not problems, "unexpected image/FPGA error semantics:\n" + "\n".join(problems)
AssertionError: unexpected image/FPGA error semantics:
delete_fpga_image: expected ['InvalidFpgaImageID.Malformed'], got InvalidFpgaImageID.NotFound

Expected (recorded AWS behavior): DeleteFpgaImage(FpgaImageId="afi-<17 hex digits>") -> HTTP 400, Code=InvalidFpgaImageID.Malformed, Message="Image ID '<that id>' is invalid." (an id in the valid afi-<8 hex digits> form that is unassigned is the one that yields InvalidFpgaImageID.NotFound / "Image ID '<id>' not found.").
Actual (emulator): HTTP 400 with Code=InvalidFpgaImageID.NotFound for the 17-hex-digit id.

The other two probes of the same check are served correctly and are not part of this cause: CreateStoreImageTask(ImageId="ami-0123456789abcdef0", Bucket=<absent bucket>) and DeregisterImage(ImageId="ami-0123456789abcdef0") both answer InvalidAMIID.Malformed. The id strings above are the check's fixed well-formed-but-absent probes, not per-run values.

## Steps to Reproduce
1. Call DeleteFpgaImage with FpgaImageId="afi-0123456789abcdef0" (the 17-hex-digit long-ID form, which AFI ids never adopted). Expect HTTP 400 with Code=InvalidFpgaImageID.Malformed and Message="Image ID 'afi-0123456789abcdef0' is invalid."; observe Code=InvalidFpgaImageID.NotFound.
2. For the complementary half of the same validation, call DeleteFpgaImage with FpgaImageId="afi-12345678" (valid 8-hex-digit form, unassigned) and expect HTTP 400 with Code=InvalidFpgaImageID.NotFound and Message="Image ID 'afi-12345678' not found.".
3. Confirm DryRun=true still short-circuits ahead of both with DryRunOperation.
Replay: ec2.image-task-and-fpga-error-semantics (and, for step 2, ec2.op-contract-delete-fpga-image-rejected).
