Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.asghc-launch-template-round-trips-imdsv2-user-data-and-its-omissions
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.asghc-launch-template-round-trips-imdsv2-user-data-and-its-omissions|run#11|AssertionError|assert got == want, f"declared values did not round-trip: got {got!r}, want {want!r}"
Issue-Commit: 620c90c23a321396910fd66a692ef2fcecf33f7f

# EC2: a launch template's declared IMDSv2 metadata options and UserData do not round-trip exactly

> _Note: this report is the ONE non-guest trace of
> `issues/things-that-now-work/20261107T075601Z-ec2-no-instance-ever-presents-a-guest.md`,
> re-filed on its own when that report's capacity-reservation cause was fixed. Its trace id and
> replay key moved here and are no longer carried there, so it is not reported as working. The
> code base may have drifted from commit `620c90c23a321396910fd66a692ef2fcecf33f7f`._

## Operation
CreateLaunchTemplate

## Description
A check declares IMDSv2 metadata options and UserData on a launch template an Auto Scaling
group launches from — and leaves the launch template's other members out — then reads the
declared values back and expects them, and only them, to round-trip.

AWS: a launch template version reports the launch parameters it was written with, member for
member: a member the writer set comes back with the value it was given, and a member the
writer left out is not reported at all (`LaunchTemplateVersion$LaunchTemplateData`, whose
response shape is the mirror of the `RequestLaunchTemplateData` the writer sent).

Emulator: the check fails with "declared values did not round-trip: got …, want …". WHICH
member diverges is not identifiable from this report: mainline's
`DescribeLaunchTemplateVersions` projection does carry `MetadataOptions` and `UserData`
(`services/service-com-amazonaws-ec2-amazonec2/src/ops/describe_launch_template_versions.rs`,
`response_launch_template_data`), and an Auto Scaling launch resolves the version's option sets
through Amazon EC2 itself
(`services/service-com-amazonaws-autoscaling-autoscaling-2011-01-01/src/state/ec2_instances.rs`,
`LaunchParameters::detail`, which reads
`ComAmazonawsEc2Amazonec2State::launch_template_instance_detail`) — both of which are
member-for-member projections that invent nothing. The diverging member has to come from a
replay of `ec2.asghc-launch-template-round-trips-imdsv2-user-data-and-its-omissions`, whose
`got`/`want` pair names it.

Why: a client that declares metadata options and UserData on a launch template and reads them
back — directly, or through the instance an Auto Scaling group launches from that version —
cannot trust what it is told, and a value it never declared appearing in the answer is as
wrong as a declared one going missing.

Fix: the member the replay names, in whichever projection drops or invents it: the launch
template version read
(`src/ops/describe_launch_template_versions.rs::response_launch_template_data`), the launch
that resolves a version's option sets (`src/state/instance_detail.rs`'s
`launch_template_instance_detail`), or the write that stored the version
(`src/ops/create_launch_template.rs`, `src/ops/create_launch_template_version.rs`).

## Evidence
From the behavioral replay:
`asghc-launch-template-round-trips-imdsv2-user-data-and-its-omissions` [mismatch]: "declared
values did not round-trip: got …, want …".

## Steps to Reproduce
Declare IMDSv2 metadata options (`HttpTokens=required` with a hop limit) and UserData on a
launch template, leaving the other members of `LaunchTemplateData` out; create an Auto Scaling
group that launches from that version; then read the declared values back and compare them —
and only them — with what was declared.
