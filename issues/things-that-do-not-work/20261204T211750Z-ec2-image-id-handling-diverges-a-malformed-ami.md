Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-image-store-restore-error-paths
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-image-store-restore-error-paths ec2-xrg-traj-instance-id-is-region-scoped
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|CreateStoreImageTask|4xx->4xx|$.Response.Errors.Error.Code
Issue-Key: ec2|CreateStoreImageTask|4xx->4xx|$.Response.Errors.Error.Message
Issue-Key: ec2|DescribeInstances|2xx->2xx|$.DescribeInstancesResponse.reservationSet.item.instancesSet.item.imageId
Issue-Commit: c40a4c08d281528f5647c12fa3f7e5ef1aae1a1f

# ec2 image-id handling diverges: a malformed AMI id is misclassified and an instance's imageId is not retained

> _Note: this issue was identified against the code base at commit `c40a4c08d281528f5647c12fa3f7e5ef1aae1a1f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStoreImageTask

## Description
Two causes, both in how the emulator handles an AMI identifier on the image path: it never applies the identifier-SHAPE check before a lookup, and it does not keep the AMI id an instance was launched from.

Cause 1 of 2: CreateStoreImageTask given a malformed AMI id reports InvalidAMIID.NotFound instead of InvalidAMIID.Malformed.
  AWS: Smithy: CreateStoreImageTask input ImageId -> ImageId (required), Bucket (required); errors = [] in the model (EC2's ec2Query protocol reports errors as untyped Code/Message pairs, so the model does not enumerate them). An EC2 AMI id is 'ami-' followed by 8 or 17 hexadecimal characters; AWS checks that SHAPE before it looks the id up, and an id that cannot be an AMI id is refused HTTP 400 with Code 'InvalidAMIID.Malformed' and Message "The image ID '<ImageId>' is malformed". The message's fixed text is "The image ID '" ... "' is malformed"; its only variable part is the ImageId exactly as the request supplied it. The separate 'InvalidAMIID.NotFound' class is for a WELL-FORMED id that no AMI carries. Recorded behavior: this step sends an id with the wrong number of hex characters and records 400 / InvalidAMIID.Malformed with that message.
  Emulator: answers HTTP 400 but with Code 'InvalidAMIID.NotFound' and Message "The image id '[<ImageId>]' does not exist" - it skips the shape check, goes straight to a catalog lookup, and additionally wraps the id in square brackets inside the quotes, which AWS does not do for this operation's single-id refusal.
  Why: a client distinguishes these two codes deliberately - 'InvalidAMIID.Malformed' is a caller bug to surface immediately, while 'InvalidAMIID.NotFound' is retried or treated as "not there yet" by image-propagation and copy-polling loops. Collapsing malformed into NotFound makes a typo'd id look like a transient absence, so such a loop retries forever instead of failing fast; and the bracketed message text breaks any consumer that parses the id back out of the message.
  Fix: the CreateStoreImageTask handler's request validation - apply the ImageId shape check before the state lookup and emit the Malformed classification with AWS's message template; the NotFound message template on this path must also stop bracketing a single id.
  Traces: ec2-image-store-restore-error-paths#task#1.

Cause 2 of 2: DescribeInstances reports an emulator-minted imageId for an instance instead of the AMI it was launched from.
  AWS: Smithy: DescribeInstances -> Reservation.Instances (Instance), member ImageId (xmlName 'imageId'). An instance's ImageId is the AMI id supplied to the launch (RunInstances ImageId, or the ImageId resolved from the launch template) and AWS reports that same id unchanged for the life of the instance; it is not re-derived. Recorded behavior: the step reads back the AMI id the trajectory launched from.
  Emulator: reports a different, locally generated AMI id in $.DescribeInstancesResponse.reservationSet.item.instancesSet.item.imageId - the launch-time ImageId is not carried into the instance record (or is replaced by an id minted from the emulator's own image catalog).
  Why: a client that reads an instance back to discover its AMI (to tag it, to decide whether a rolling replacement is needed, to re-launch an identical instance, or to correlate an instance with the image pipeline that built it) is handed an id that does not identify the image it ran. Because the fixture exercises Region scoping, the practical effect is that an instance appears to have been launched from an image it was never launched from.
  Fix: the instance state record and the DescribeInstances serializer - persist the ImageId resolved at launch and emit it verbatim rather than resolving an image at describe time.
  Traces: ec2-xrg-traj-instance-id-is-region-scoped#task#8.

Related open issues that do NOT carry either step's replay key, so neither cluster is covered by them: 20261116T091224Z-ec2-iam-imagebuilder-the-ec2-image-catalog-is.md (Region scoping of the image catalog), 20261127T205235Z-ec2-aws-owned-ami-snapshot-and-prefix-list.md (AWS-owned AMI catalog).

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up).

Cause 1 - fixture ec2-image-store-restore-error-paths, step task#1, CreateStoreImageTask, expected 400 / actual 400:
  $.Response.Errors.Error.Code: value_mismatch (expected 'InvalidAMIID.Malformed', got 'InvalidAMIID.NotFound')
  $.Response.Errors.Error.Message: value_mismatch (expected "The image ID 'ami-0000000000deadbee' is malformed", got "The image id '[ami-0000000000deadbee]' does not exist")
Message anatomy: fixed text "The image ID '" + "' is malformed"; the variable part is the ImageId echoed from the request (here an id whose hex component is 19 characters, so it cannot be an AMI id). The emulator's text is a different template AND the wrong error class.
Smithy (services/service-com-amazonaws-ec2-amazonec2): CreateStoreImageTask input {ImageId: ImageId required, Bucket: String required, S3ObjectTags, DryRun}, output {ObjectKey}, errors [].

Cause 2 - fixture ec2-xrg-traj-instance-id-is-region-scoped, step task#8, DescribeInstances, expected 200 / actual 200:
  $.DescribeInstancesResponse.reservationSet.item.instancesSet.item.imageId: value_mismatch (expected the AMI id the instance was launched from, got an emulator-minted id; recorded values 'ami-04b938437b69a2c9c' vs 'ami-0000001000c178fd0')
The requirement is the identity rule - imageId must equal the ImageId used at launch - not either literal id, which is per-run state.

The replay report marks both clusters stub_path="" and owned_by=[].

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Cause 1: replay fixture ec2-image-store-restore-error-paths step task#1 - POST / with Action=CreateStoreImageTask, an ImageId whose hex component is not 8 or 17 characters (the fixture uses ami-0000000000deadbee) and a Bucket. Expect HTTP 400 with Code 'InvalidAMIID.Malformed' and Message "The image ID '<the supplied id>' is malformed"; observe Code 'InvalidAMIID.NotFound' and Message "The image id '[<the supplied id>]' does not exist".
3. Cause 2: replay fixture ec2-xrg-traj-instance-id-is-region-scoped through step task#8 - launch an instance from a known AMI id earlier in the trajectory, then DescribeInstances and read $.DescribeInstancesResponse.reservationSet.item.instancesSet.item.imageId. Observe it is an id the emulator minted rather than the AMI id supplied at launch.
4. Re-run replay_wire_corpus after the fix and confirm both steps pass.
