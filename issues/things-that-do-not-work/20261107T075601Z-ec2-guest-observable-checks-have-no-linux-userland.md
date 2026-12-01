Issue-Severity: CRITICAL
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.arm64-t4g-micro-guest-reports-aarch64 ec2.arm64-x86-64-binary-execution-in-the-guest-rejected ec2.arm64-x86-64-payload-runs-on-t3-micro-and-is-rejected-on-t4g-micro ec2.cpuopts-threads-per-core-one-observed-in-guest ec2.capres-cancel-with-a-running-instance-releases-it-without-stopping-the-guest ec2.concurrent-modify-instance-capacity-reservation-attributes-race ec2.diops-io2-provisioned-iops-outrun-gp3-baseline-measured-by-fio-in-one-guest ec2.dsnapinc-changed-blocks-across-unrelated-lineages-rejected-same-lineage-lists-guest-block ec2.dvolgrow-capacity-added-by-modify-volume-is-unusable-until-resize2fs ec2.dvolgrow-root-volume-grows-online-and-only-growpart-reaches-the-live-root-filesystem ec2.ebsio-snapshot-restored-into-another-availability-zone-carries-the-payload ec2.ec2-attach-volume-across-availability-zones-rejected ec2.ec2-concurrent-attach-of-one-volume-to-two-instances-yields-a-single-winner ec2.ec2-ebs-volume-bytes-survive-detach-and-reattach-to-a-different-instance ec2.ec2-instance-store-bytes-vanish-across-stop-start-while-ebs-bytes-persist ec2.ec2-instance-type-change-is-visible-to-the-guest-and-matches-the-catalog ec2.ec2-instance-user-data-executes-and-the-guest-reports-the-nonce ec2.ec2-launch-with-a-private-ip-already-in-use-rejected ec2.ec2-security-group-ingress-decides-whether-the-instance-answers ec2.ec2-snapshot-restores-the-exact-bytes-written-to-the-source-volume ec2.ec2-stop-start-preserves-root-volume-bytes-and-reassigns-the-public-ip ec2.hibernate-restores-the-running-process-and-a-plain-stop-does-not ec2.idvdoc-foreign-signature-rejected-as-proof-of-this-document ec2.idvdoc-signature-verifies-against-the-aws-public-certificate ec2.imdshop-container-on-the-default-bridge-blocked-at-hop-limit-1-and-served-at-2 ec2.multiattach-detaching-one-guest-leaves-the-other-attachment-live-and-its-bytes-intact ec2.nvme-instance-store-guest-device-path-rejected-as-an-ebs-attachment-point ec2.nvme-instance-store-namespace-is-nvme-while-the-xen-ebs-root-stays-xvd ec2.nvme-instance-store-serial-to-device-mapping-and-data-survive-a-reboot ec2.secip-assigning-more-private-ips-than-the-instance-type-permits-rejected ec2.secip-hot-attached-second-eni-appears-in-the-guest-as-a-new-interface-with-its-own-address ec2.secip-secondary-private-ip-is-reachable-from-a-peer-only-when-the-eni-holds-it ec2.shutdown-api-termination-disabled-rejects-terminate-but-still-permits-stop ec2.shutdown-in-guest-halt-with-stop-behavior-leaves-it-stopped-and-restartable ec2.shutdown-in-guest-halt-with-terminate-behavior-terminates-the-instance ec2.srcdest-check-enforcement-gates-appliance-forwarded-traffic
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.arm64-t4g-micro-guest-reports-aarch64|_poll#17|Timeout|time.sleep(interval_s)
Issue-Key: ec2.arm64-x86-64-binary-execution-in-the-guest-rejected|_poll#18|Timeout|time.sleep(interval_s)
Issue-Key: ec2.arm64-x86-64-payload-runs-on-t3-micro-and-is-rejected-on-t4g-micro|_poll#18|Timeout|time.sleep(interval_s)
Issue-Key: ec2.cpuopts-threads-per-core-one-observed-in-guest|_poll#21|Timeout|time.sleep(interval_s)
Issue-Key: ec2.capres-cancel-with-a-running-instance-releases-it-without-stopping-the-guest|_poll#12|Timeout|time.sleep(interval_s)
Issue-Key: ec2.concurrent-modify-instance-capacity-reservation-attributes-race|_poll_until#20|Timeout|time.sleep(interval_s)
Issue-Key: ec2.diops-io2-provisioned-iops-outrun-gp3-baseline-measured-by-fio-in-one-guest|_poll#18|Timeout|time.sleep(interval_s)
Issue-Key: ec2.dsnapinc-changed-blocks-across-unrelated-lineages-rejected-same-lineage-lists-guest-block|_run_guest#29|Timeout|time.sleep(5)
Issue-Key: ec2.dvolgrow-capacity-added-by-modify-volume-is-unusable-until-resize2fs|_run_guest#26|Timeout|time.sleep(5)
Issue-Key: ec2.dvolgrow-root-volume-grows-online-and-only-growpart-reaches-the-live-root-filesystem|_run_guest#33|Timeout|time.sleep(5)
Issue-Key: ec2.ebsio-snapshot-restored-into-another-availability-zone-carries-the-payload|_poll_until#20|Timeout|time.sleep(interval_s)
Issue-Key: ec2.ec2-attach-volume-across-availability-zones-rejected|_poll_until#33|Timeout|time.sleep(interval_s)
Issue-Key: ec2.ec2-concurrent-attach-of-one-volume-to-two-instances-yields-a-single-winner|_poll_until#26|Timeout|time.sleep(interval_s)
Issue-Key: ec2.ec2-ebs-volume-bytes-survive-detach-and-reattach-to-a-different-instance|_poll_until#20|Timeout|time.sleep(interval_s)
Issue-Key: ec2.ec2-instance-store-bytes-vanish-across-stop-start-while-ebs-bytes-persist|_poll#27|Timeout|time.sleep(interval_s)
Issue-Key: ec2.ec2-instance-type-change-is-visible-to-the-guest-and-matches-the-catalog|_poll_until#13|Timeout|time.sleep(interval_s)
Issue-Key: ec2.ec2-instance-user-data-executes-and-the-guest-reports-the-nonce|_poll_until#11|Timeout|time.sleep(interval_s)
Issue-Key: ec2.ec2-launch-with-a-private-ip-already-in-use-rejected|_poll_until#12|Timeout|time.sleep(interval_s)
Issue-Key: ec2.ec2-security-group-ingress-decides-whether-the-instance-answers|_poll_until#14|Timeout|time.sleep(interval_s)
Issue-Key: ec2.ec2-snapshot-restores-the-exact-bytes-written-to-the-source-volume|_poll_until#17|Timeout|time.sleep(interval_s)
Issue-Key: ec2.ec2-stop-start-preserves-root-volume-bytes-and-reassigns-the-public-ip|_poll_until#10|Timeout|time.sleep(interval_s)
Issue-Key: ec2.hibernate-restores-the-running-process-and-a-plain-stop-does-not|_poll#3|Timeout|time.sleep(interval_s)
Issue-Key: ec2.idvdoc-foreign-signature-rejected-as-proof-of-this-document|_poll_until#13|Timeout|time.sleep(interval_s)
Issue-Key: ec2.idvdoc-signature-verifies-against-the-aws-public-certificate|_poll_until#14|Timeout|time.sleep(interval_s)
Issue-Key: ec2.imdshop-container-on-the-default-bridge-blocked-at-hop-limit-1-and-served-at-2|_run_guest#10|Timeout|time.sleep(5)
Issue-Key: ec2.multiattach-detaching-one-guest-leaves-the-other-attachment-live-and-its-bytes-intact|_poll_until#19|Timeout|time.sleep(interval_s)
Issue-Key: ec2.nvme-instance-store-guest-device-path-rejected-as-an-ebs-attachment-point|_poll#14|Timeout|time.sleep(interval_s)
Issue-Key: ec2.nvme-instance-store-namespace-is-nvme-while-the-xen-ebs-root-stays-xvd|_poll#16|Timeout|time.sleep(interval_s)
Issue-Key: ec2.nvme-instance-store-serial-to-device-mapping-and-data-survive-a-reboot|_poll#16|AssertionError|raise AssertionError(
Issue-Key: ec2.secip-assigning-more-private-ips-than-the-instance-type-permits-rejected|_poll#19|Timeout|time.sleep(interval_s)
Issue-Key: ec2.secip-hot-attached-second-eni-appears-in-the-guest-as-a-new-interface-with-its-own-address|_poll#19|AssertionError|raise AssertionError(
Issue-Key: ec2.secip-secondary-private-ip-is-reachable-from-a-peer-only-when-the-eni-holds-it|_poll#14|Timeout|time.sleep(interval_s)
Issue-Key: ec2.shutdown-api-termination-disabled-rejects-terminate-but-still-permits-stop|_poll#12|Timeout|time.sleep(interval_s)
Issue-Key: ec2.shutdown-in-guest-halt-with-stop-behavior-leaves-it-stopped-and-restartable|_poll#12|Timeout|time.sleep(interval_s)
Issue-Key: ec2.shutdown-in-guest-halt-with-terminate-behavior-terminates-the-instance|_poll#12|Timeout|time.sleep(interval_s)
Issue-Key: ec2.srcdest-check-enforcement-gates-appliance-forwarded-traffic|_poll#6|Timeout|time.sleep(interval_s)
Issue-Commit: 620c90c23a321396910fd66a692ef2fcecf33f7f

# EC2: the guest an instance presents has no Linux userland, so 36 guest-observable checks never converge

> _Note: this report is the GUEST half of
> `issues/things-that-now-work/20261107T075601Z-ec2-no-instance-ever-presents-a-guest.md`,
> re-filed on its own when that report's capacity-reservation cause (an `open` reservation
> consumed implicitly by a matching launch, and a cancelled or expired reservation releasing
> every seat it held) was fixed. These 36 trace ids and their replay keys moved here and are no
> longer carried there, so none of them is reported as working. The code base may have drifted
> from commit `620c90c23a321396910fd66a692ef2fcecf33f7f`._

## Operation
RunInstances

## Description
An EC2 instance now boots a guest and answers a shell document in it — the in-process guest
substrate exists (`services/common/src/posix_shell_session.rs` with its utility modules, and the
per-instance guest in `services/service-com-amazonaws-ec2-amazonec2/src/state/guest_*.rs`) — but
the userland that guest presents is too thin for any of these checks, so each one still ends at
its wait or on its first read of the guest.

AWS: a launched instance runs a full Linux userland. The checks in the trace list use it as
one: they run `awk`, `fio`, `resize2fs`, `growpart`, `mkfs`, `dd` and `docker` through
`AWS-RunShellScript`, build and execute an x86-64 or aarch64 ELF payload and grade its exit
status, enumerate attached EBS volumes and instance-store NVMe namespaces as block devices and
read and write their bytes, reach another instance's address through security-group admission
and source/dest check, answer IMDS over the guest's own network stack at a hop limit, and
resume a process the instance was hibernated with (recorded behavior; the EC2 model says
nothing about guest execution).

Emulator: the guest answers only the commands the shared session performs. The replay shows the
shapes this takes:
- `rc=127 stderr='sh: awk: command not found'` for the volume/IOPS/filesystem checks (`diops`,
  `dsnapinc`, `dvolgrow`), which also need `fio`, `resize2fs` and `growpart`;
- `Status='Failed'` with the payload markers empty for the architecture checks
  (`arm64-…`), which need a caller-supplied ELF binary to be executed and its exit status
  graded, and `GUEST-UNAME-M ''` where the kernel must report `aarch64` on Graviton;
- `the guest never saw a 1 GiB block device appear`, `guest A never reported a write`,
  `verdicts[winner]` not starting with `disk ` for the EBS/instance-store/multi-attach checks,
  which need the guest to enumerate attachments as devices and to hold their bytes;
- a 60 s timeout for the reachability, IMDS-hop-limit, identity-document, hibernate and
  shutdown-behavior checks, which need in-guest networking between two instances and an
  in-guest `halt`.

Why: the guest-observable half of EC2 is unobservable, so a client cannot distinguish "the
behaviour is wrong" from "nothing ever happened" — a wrong security group, a wrong route, a
wrong device mapping and a correct one all produce the same empty observation.

Fix: this is a PLATFORM BLOCKER as filed, not a handler's answer. Serving it means building,
in-process, the capabilities the checks use, each in the substrate that owns it:
- a usable userland in the shared guest shell
  (`services/common/src/posix_shell_session.rs` and its `posix_shell_*` utility modules): the
  text utilities a shell script needs (`awk` first — four checks stop on it), then the storage
  tools (`mkfs`, `resize2fs`, `growpart`, `fio`) over the guest's own volumes;
- execution of a caller-supplied native binary with its real exit status, refused for the
  wrong architecture (`src/state/guest_commands.rs`); the project's code-execution guidance
  names an emulated-CPU route for a native image, which is the only honest way to grade an
  x86-64 payload on an aarch64 instance type;
- block devices the guest enumerates for every attachment, EBS and instance-store NVMe alike,
  holding bytes across detach/reattach, stop/start, snapshot/restore and reboot
  (`src/state/guest_block_devices.rs`, `src/state/guest_disk_io.rs`,
  `src/state/guest_filesystem.rs`);
- in-guest networking between two instances under security-group admission and source/dest
  check, and IMDS answered at a hop limit, including from a container on the default bridge
  (`src/state/guest_sockets.rs`, `src/state/guest_http_client.rs`,
  `src/state/security_group_admission.rs`);
- an in-guest `halt` that honours `InstanceInitiatedShutdownBehavior`, and a hibernate that
  restores the process the instance was running (`src/state/instance_hibernation.rs`).
No container or external-process runtime is available to the emulator, so none of this can be
delegated; each item is in-process work in the files named above. They are independent, and
`awk` plus the storage tools is the smallest piece that moves more than one check.

## Evidence
From the behavioral replay (after the capacity-reservation fix): 31 of the 38 checks of the
original bundle still fail. For these 36:
- `diops-…`, `dsnapinc-…`, `dvolgrow-capacity-added-…`: "the guest script was 'Failed'; rc=127
  stdout='' stderr='sh: awk: command not found'".
- `arm64-t4g-micro-guest-reports-aarch64`: "the kernel on a t4g.micro launched from an arm64
  AMI must report machine 'aarch64'; the guest reported ''".
- `arm64-x86-64-binary-execution-in-the-guest-rejected`,
  `arm64-x86-64-payload-runs-on-t3-micro-…`: "the invocation itself must complete — the graded
  failure is the payload's exit status, not the command's; got 'Failed'".
- `ebsio-…`, `ec2-attach-volume-across-availability-zones-rejected`,
  `ec2-ebs-volume-bytes-survive-detach-and-reattach-…`, `multiattach-…`,
  `ec2-concurrent-attach-…`: the guest never reported the write or the device.
- `nvme-…`, `secip-…`: "the SSM agent on i-… coming Online not met within ~47s" and
  "Check timed out after 60.0s".
- `capres-cancel-with-a-running-instance-releases-it-without-stopping-the-guest`: the seat
  release this check asserts first is FIXED (see the resolved report); the check now runs on to
  its guest half and times out there, which is why its trace and key are carried here.
- every other trace: "Error: Check timed out after 60.0s".

## Steps to Reproduce
Replay the behavioral suite and re-run every check in trace_ids: launch an instance and wait on
any guest-visible effect — the UserData nonce, an `AWS-RunShellScript` invocation that runs
`awk` or `fio`, a volume's bytes after detach/reattach or snapshot/restore, an instance-store
NVMe namespace across a reboot, reachability from a peer instance on a security-group-admitted
port, IMDS at hop limit 1 and 2, an in-guest `halt`, or a process resumed after hibernation.
