Issue-Severity: CRITICAL
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Resolution: PARTIAL
Issue-Trace-Ids: ec2.capres-open-reservation-consumed-implicitly-while-a-targeted-one-is-untouched
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.capres-open-reservation-consumed-implicitly-while-a-targeted-one-is-untouched|_poll#18|Timeout|time.sleep(interval_s)
Issue-Commit: 620c90c23a321396910fd66a692ef2fcecf33f7f

# EC2: no instance ever presents a guest, so 38 guest-observable checks never converge

> _Note: this report was filed as ONE cause carrying 38 trace ids and their replay keys, on the
> claim that an EC2 instance never presents a guest at all. The code base has drifted a long way
> from commit `620c90c23a321396910fd66a692ef2fcecf33f7f`: an in-process guest now exists
> (`services/common/src/posix_shell_session.rs` and
> `services/service-com-amazonaws-ec2-amazonec2/src/state/guest_*.rs`), so the 38 keys no longer
> share one cause. The cause fixed here is the CAPACITY-RESERVATION one a replay separated out —
> see `## Fix status`. The 37 keys that are NOT fixed moved to two reports of their own and are no
> longer carried here, so none of them is reported as working._

## Fix status

FIXED, and the one trace id and replay key this report still carries:
`ec2.capres-open-reservation-consumed-implicitly-while-a-targeted-one-is-untouched` — a Capacity
Reservation's remaining capacity now counts exactly the instances it is holding capacity for.
A launch whose preference is `open` takes a seat of any reservation whose match criteria is
`open` and whose instance type, platform, Availability Zone and tenancy match it ("the instance
can run in any `open` Capacity Reservation that has matching attributes (instance type,
platform, Availability Zone, and tenancy)", `CapacityReservationPreference`; "`open` — the
Capacity Reservation accepts all instances that have matching attributes … without specifying
any additional parameters" against "`targeted` — … only accepts instances that … explicitly
target the Capacity Reservation", `CapacityReservation$InstanceMatchCriteria`), leaving a
`targeted` reservation untouched; and a reservation that has stopped holding what it reserved —
`cancelled` or `expired`, both of which the model words as "the reserved capacity is no longer
available for your use" (`CapacityReservation$State`), a cancel "releases the reserved capacity"
(`CancelCapacityReservation`) — reports its whole reserved capacity as remaining with no
capacity allocation and no instance usage, while its instances keep running, and no launch can
take capacity out of it.
The seat-release half of
`ec2.capres-cancel-with-a-running-instance-releases-it-without-stopping-the-guest`
("AvailableInstanceCount must be back to TotalInstanceCount 1, got 0") is fixed by the same
change; that check now runs on to its guest half and stops there, which is why its trace id and
key are carried by the guest report below rather than here.

NOT FIXED — re-filed on their own, with their trace ids and replay keys:
- the guest-observable half, 36 traces and keys, as
  `issues/things-that-do-not-work/20261107T075601Z-ec2-guest-observable-checks-have-no-linux-userland.md`
  — a platform blocker: the guest shell has no Linux userland (`awk`, `fio`, `resize2fs`,
  `growpart`), no execution of a caller-supplied native payload, no block devices a guest
  enumerates, no in-guest networking at a hop limit and no hibernate resume. The substrate that
  must change is named there (`services/common/src/posix_shell_session.rs`,
  `services/service-com-amazonaws-ec2-amazonec2/src/state/guest_*.rs`);
- the one non-guest trace, the launch-template round-trip, as
  `issues/things-that-do-not-work/20261107T075601Z-ec2-launch-template-declared-values-do-not-round-trip.md`
  — the diverging member is not identifiable without a replay of that check's `got`/`want` pair.

The text below is the record of what this bundle reported, unchanged.

## Operation
RunInstances

## Description
An EC2 instance never presents a guest or converges to the state a waiter needs, so 37 checks
spin to the 60s budget and one launch-template round-trip check fails its comparison.

AWS: a launched instance boots, runs its UserData, serves IMDS (hop limit and token TTL
enforced), registers an SSM agent that comes Online, exposes its attached volumes as block
devices whose bytes survive detach/reattach, stop/start and snapshot/restore, reports
instance-store volumes as NVMe namespaces, answers on its security-group-admitted ports,
honours source/dest check, and advances through stop/start/terminate — and the identity
document, hibernate-resume, capacity-reservation consumption and shutdown-behavior paths each
settle to an observable state (recorded behavior). The launch-template check declares IMDSv2
metadata options and UserData (and leaves other members out) and expects the declared values —
and only those — to round-trip.

Emulator: none of this converges: every guest check ends "Check timed out after 60.0s" (two of
them as an explicit assertion that the SSM agent never came Online within the wait), and the
launch-template check fails with "declared values did not round-trip".

Why: the entire guest-observable half of EC2 — UserData execution, IMDS, EBS/instance-store
data, in-guest networking, shutdown behaviour, identity documents — is unobservable, and a
client cannot distinguish "the behaviour is wrong" from "nothing ever happened".

Fix: the EC2 instance runtime and state convergence (guest boot/UserData, IMDS service, volume
data plane, instance state machine) behind these waits. Every check in the trace list needs a
guest to exist: SSH/SSM into a booted instance, in-guest binaries (an x86-64 payload, `fio`,
`resize2fs`, `growpart`), IMDS answered over the guest's own network stack at a hop limit, and
block devices a guest kernel enumerates.

The launch-template key is the one check of this set that may not need a guest: mainline's
`DescribeLaunchTemplateVersions` projection does carry `MetadataOptions` and `UserData`
(`services/service-com-amazonaws-ec2-amazonec2/src/ops/describe_launch_template_versions.rs`,
`response_launch_template_data`), and an Auto Scaling launch resolves the version's option sets
through Amazon EC2 itself
(`services/service-com-amazonaws-autoscaling-autoscaling-2011-01-01/src/state/ec2_instances.rs`,
`LaunchParameters::detail`), so which declared value does not round-trip is not identifiable
from this report alone — the member that diverges has to come from a replay of
`ec2.asghc-launch-template-round-trips-imdsv2-user-data-and-its-omissions`.

## Evidence
From the behavioral replay:
- the capacity-reservation checks: the `open` reservation's `AvailableInstanceCount` never
  dropped for a launch that named none, so the check polled to its budget; and after
  `CancelCapacityReservation` with a running instance, "a cancelled reservation must release
  every seat it held: AvailableInstanceCount must be back to TotalInstanceCount 1, got 0".
- the guest checks: "Error: Check timed out after 60.0s"
  (nvme-instance-store-serial-to-device-mapping... and secip-hot-attached-second-eni... fail as
  "the SSM agent on i-... coming Online not met within ~47s").
- asghc-launch-template-round-trips-imdsv2-user-data-and-its-omissions [mismatch]: "declared
  values did not round-trip: got ..., want ...".

## Steps to Reproduce
Replay the behavioral suite and re-run every check in trace_ids: reserve capacity with the
`open` match criteria and launch an instance that names no reservation, then read the
reservation's remaining capacity, and cancel a reservation a running instance is in; launch an
instance and wait on any guest-visible effect (UserData nonce, SSM agent Online, volume bytes,
in-guest reachability); and declare IMDSv2 metadata options and UserData on a launch template an
Auto Scaling group launches from, then read the declared values back.
