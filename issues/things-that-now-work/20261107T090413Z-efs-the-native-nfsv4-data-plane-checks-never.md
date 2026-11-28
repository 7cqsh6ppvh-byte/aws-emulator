Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: efs.efs-nfs-mount-write-read-round-trip efs.efs-nfs-two-node-posix-coherence-and-a-nonempty-rmdir-is-rejected
Issue-Shape-Id: com.amazonaws.efs#MagnolioAPIService_v20150201
Issue-Key: efs.efs-nfs-mount-write-read-round-trip|_poll_until#29|Timeout|time.sleep(interval_s)
Issue-Key: efs.efs-nfs-two-node-posix-coherence-and-a-nonempty-rmdir-is-rejected|_poll_until#28|Timeout|time.sleep(interval_s)
Issue-Commit: 2d393b0b08d4e0faded23ebb784005e509785021

# efs: the native NFSv4 data-plane checks never reach a verdict — an EFS mount target reported `available` is never mountable, and both NFS scenarios are killed at the 60s cap (2 causes)

> _Note: this issue was identified against the code base at commit `2d393b0b08d4e0faded23ebb784005e509785021`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateMountTarget

## Description
Two net-new root causes in the EFS native (NFS) data plane. Both are grounded in checks that are cut off with "Check timed out after 60.0s" having reached no assertion at all, so the emulator returns no verdict for any claim either check makes. Neither check is covered by an open issue: 20261104T054216Z-efs-mount-target-file-system-refusals-use-emulator.md (mount-target refusal wording / invented CIDR for IpAddress) and 20261029T195311Z-elasticfilesystem-efs-mount-targets-ignore-ec2-subnet-state.md are control-plane findings and carry neither replay key; the three timeout issues of the same SHAPE (20261023T153329Z-efs-lambda-the-shared-efs-mount-check-never.md, 20261024T012650Z-efs-lambda-the-shared-efs-access-point-lambda.md, 20261104T054216Z-ecs-efs-logs-the-shared-efs-fargate-scenario.md) are Lambda/ECS compute flows, not the NFS mount path.

Cause 1 of 2: a mount target the control plane reports as LifeCycleState=available is not actually serving NFSv4 at its own IpAddress, so a single-node mount/write/read round trip never converges. Failing check: efs.efs-nfs-mount-write-read-round-trip.
AWS: Smithy: CreateMountTarget (POST /2015-02-01/mount-targets, 200) returns MountTargetDescription with required MountTargetId (^fsmt-[0-9a-f]{8,40}$), required LifeCycleState, plus IpAddress (^[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}$) and NetworkInterfaceId; DescribeMountTargets (GET /2015-02-01/mount-targets) reports the same description. What `available` MEANS on AWS is the data-plane promise behind those fields: the NFSv4.1 server is reachable at that IpAddress inside the VPC on TCP 2049, so `mount -t nfs4 -o nfsvers=4.1,...  <IpAddress>:/ /mnt/x` succeeds, a file written through the mount is read back byte-for-byte, and the mount is genuinely NFS — `findmnt -no FSTYPE` is exactly `nfs4` and `stat -f -c %T` is `nfs`. Recorded behavior only for the mount itself (no modelled operation describes it); the check's own retry loop allows six mount attempts 10s apart before giving up with exit 32.
Emulator: the check is killed at the suite's 60s cap with no assertion reached, so at least one of its bounded waits never converges: DescribeFileSystems LifeCycleState -> `available` (180s budget), DescribeMountTargets LifeCycleState -> `available` (180s budget), the EC2 instance_running waiter, SSM DescribeInstanceInformation PingStatus -> `Online` (300s budget), or SSM GetCommandInvocation reaching a terminal Status (240s budget) for the AWS-RunShellScript invocation that performs the mount. The emulator answers the EFS control-plane creates and hands back an fsmt- id with an IpAddress, but nothing behind that address ever completes the round trip, and no SSM command result carrying SIM2REAL_CONTENT/SIM2REAL_FSTYPE/SIM2REAL_MAGIC is ever produced.
Why: a client that provisions EFS the documented way — create file system, wait for available, create a mount target, wait for available, mount it from an instance — blocks forever instead of getting a filesystem. Every workload built on EFS (write a file, read it back, confirm the mount is nfs4) is unreachable, and an `available` LifeCycleState on this emulator cannot be trusted as a signal that the filesystem can be used at all.
Fix: the EFS native data plane: the NFSv4.1 listener the mount target's IpAddress must answer on, plus whatever binds a mount-target record in the efs service crate's state to that listener, and the lifecycle transition that is allowed to report `available` only once it answers. The convergence of the surrounding EC2 run/instance-running and SSM Online/GetCommandInvocation path this scenario drives is part of the same gap (see also the open EC2/SSM issue 20261103T200742Z-ec2-ssm-cloudformation-deployed-ec2-ssm-estates-are-unusable-instance.md).
Traces: efs.efs-nfs-mount-write-read-round-trip.

Cause 2 of 2: the two-node, cross-AZ POSIX coherence scenario over the same mount never reaches a verdict, so none of EFS's shared-filesystem POSIX semantics is observable. Failing check: efs.efs-nfs-two-node-posix-coherence-and-a-nonempty-rmdir-is-rejected.
AWS: recorded behavior only (POSIX/NFSv4 semantics, not a modelled operation). On AWS one EFS file system mounted from two instances in two availability zones behaves as one POSIX filesystem: a barrier file one node creates and fsyncs becomes visible to the peer; close-to-open consistency makes a file a peer wrote, fsynced and closed readable with identical bytes on the next open; concurrent O_APPEND writers never leave a TORN record (records stay whole and checksum-valid, though NFS may legitimately lose an interleaved record, which the check deliberately does not assert); `os.link` gives two paths one inode with st_nlink 2 as observed from the node that created neither, and unlinking one leaves the survivor with the data and st_nlink 1; `os.rename` over a live name is atomic, so a reader only ever sees one of the two whole contents; and `os.rmdir` on a non-empty directory fails with errno ENOTEMPTY and leaves the directory and its occupant untouched, while the same rmdir succeeds once the occupant is removed.
Emulator: the check is killed at the suite's 60s cap with no assertion reached. Its own budgets are far larger (_FS_TIMEOUT_S/_MT_TIMEOUT_S 300s, _SSM_ONLINE_TIMEOUT_S 600s, _SSM_COMMAND_TIMEOUT_S 900s, _NODE_BARRIER_TIMEOUT_S 420s), so the emulator produces none of the intermediate states those waits need: no pair of instances running the per-node script, and no SIM2REAL_JSON payload reporting fstype/fstype_magic, shared_all_valid, nlink_a/nlink_b/same_inode, rename_seen, or rmdir_errno. In particular the ENOTEMPTY refusal and the hard-link identity are never exercised.
Why: a client that treats EFS as a shared POSIX filesystem across nodes — lock/barrier files, atomic rename-into-place deploys, hard links, rmdir refusals — gets no behavior at all from the emulator, and code that depends on those semantics cannot be tested against it. A write-through object store or a per-node local directory would also satisfy the naive round trip, so the absent cross-node coherence is exactly the fidelity that is missing.
Fix: the EFS native data plane again (one shared filesystem backing store served over NFSv4.1 to every mount target of a file system, with POSIX link/rename/rmdir semantics and ENOTEMPTY on a non-empty rmdir), together with the EC2+SSM execution path that lets two instances run a command concurrently against it.
Traces: efs.efs-nfs-two-node-posix-coherence-and-a-nonempty-rmdir-is-rejected.

## Evidence
Behavioral replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: efs 19/28 (68%), 9 failed. Seven of those nine are already owned by open issues; the two below are not.

[mismatch] efs.efs-nfs-mount-write-read-round-trip — Error: Check timed out after 60.0s. No assertion in the body was reached. The check's blocking waits, from its source as the suite report prints it: _wait_fs_state(efs, fs_id, "available", timeout_s=180.0, interval_s=5.0); _wait_mt_state(efs, mt_id, "available", timeout_s=180.0, interval_s=5.0); ec2.get_waiter("instance_running").wait(...); _wait_ssm_online(ssm, instance_id, timeout_s=300.0) polling DescribeInstanceInformation for PingStatus == "Online"; _wait_ssm_command(ssm, command_id, instance_id, timeout_s=240.0) polling GetCommandInvocation for a terminal Status. The first assertion it would have reached is `invocation["Status"] == "Success"` for the AWS-RunShellScript invocation that runs `sudo mount -t nfs4 -o nfsvers=4.1,rsize=1048576,wsize=1048576,hard,timeo=600,retrans=2,noresvport <mt_ip>:/ /mnt/sim2real-efs-test` (six attempts, 10s apart, else exit 32), then `marker in SIM2REAL_CONTENT`, `SIM2REAL_FSTYPE == "nfs4"` and `SIM2REAL_MAGIC == "nfs"`. None of those values was ever produced.

[mismatch] efs.efs-nfs-two-node-posix-coherence-and-a-nonempty-rmdir-is-rejected — Error: Check timed out after 60.0s. No assertion reached, despite the check's own much larger budgets (_FS_TIMEOUT_S=300.0, _MT_TIMEOUT_S=300.0, _SSM_ONLINE_TIMEOUT_S=600.0, _SSM_COMMAND_TIMEOUT_S=900.0, _NODE_BARRIER_TIMEOUT_S=420.0). The per-node script it drives over SSM on two instances in two AZs emits a single `SIM2REAL_JSON {...}` line carrying fstype (expected exactly "nfs4"), fstype_magic ("nfs"), shared_all_valid/own_a_all_valid (no torn 512-byte record), nlink_a/nlink_b == 2 with same_inode true, nlink_b_after == 1 after A unlinks its path, rename_seen containing only whole contents across A's os.rename over `live`, rmdir_errno == "ENOTEMPTY" with ne_still_there true and ne_occupant == "occupant", and rmdir_after_clear == "ok". No such line was produced: the emulator never got the two nodes to the point of mounting the filesystem, so the barrier files the two nodes synchronise on (`ready-A`/`ready-B`, `A2-done`, `obs-ready`, `renamed`, `obs-done`, `unlinked`, `ne-cleared`, `A-final`) were never exchanged either.

Both checks are tagged concern:data-plane / dp:native / plane:data and declare SERVICES = ["efs"]; the suite lists both under the `efs` heading.

## Steps to Reproduce
1. git clone the repo; build and boot the emulator from this checkout.
2. Replay simparity-behavioral-aws-v1 checks efs.efs-nfs-mount-write-read-round-trip and efs.efs-nfs-two-node-posix-coherence-and-a-nonempty-rmdir-is-rejected. Observe "Check timed out after 60.0s" for each, with no assertion outcome.
3. Minimal repro of cause 1: CreateFileSystem(CreationToken=<token>) and poll DescribeFileSystems(FileSystemId=...) until LifeCycleState == "available"; create a VPC with a public subnet and a security group allowing TCP 2049 from itself; CreateMountTarget(FileSystemId=..., SubnetId=..., SecurityGroups=[sg]) and poll DescribeMountTargets(MountTargetId=...) until LifeCycleState == "available"; read its IpAddress. Launch an EC2 instance in that subnet with an SSM-enabled instance profile, wait for instance_running and for DescribeInstanceInformation PingStatus == "Online".
4. SendCommand(DocumentName="AWS-RunShellScript") with: `mount -t nfs4 -o nfsvers=4.1,hard,timeo=600,retrans=2,noresvport <IpAddress>:/ /mnt/x`; write a marker file through the mount; `cat` it back; `findmnt -no FSTYPE /mnt/x`; `stat -f -c %T /mnt/x`. Expect GetCommandInvocation Status "Success", the marker read back byte-for-byte, FSTYPE exactly `nfs4` and statfs magic `nfs`. Observe that the invocation never reaches a terminal status / the mount never succeeds.
5. Minimal repro of cause 2: with the same file system, create a mount target in a SECOND availability zone's subnet and launch one instance per zone; run concurrently on both nodes a script that (a) creates and fsyncs a barrier file and waits for the peer's, (b) appends 200 checksum-stamped 512-byte records with O_APPEND+fsync into one shared file, (c) on node A writes two blobs, `os.mkdir`s a directory, `os.link`s two paths to one file and creates a non-empty directory, (d) on node B reads A's bytes back, stats both links expecting one inode and st_nlink 2, calls os.rmdir on the non-empty directory expecting OSError errno ENOTEMPTY with the directory and its occupant intact, and watches `live` across A's os.rename seeing only whole contents, (e) on A rmdir's the directory once B has emptied it, expecting success.
## Resolution note (added when this report was moved)

Cause 1 is fixed: `efs.efs-nfs-mount-write-read-round-trip` passes, and its replay key is reported `fixed`.

Cause 2 is fixed on the side this report names as the EFS data plane's, and NOT on the compute
side the same scenario needs. Fixed here: one shared backing store served over NFSv4.1 by EVERY
mount target of a file system, reachable by every name a client mounts it with — the name Amazon
EFS publishes for the file system, resolved to the mount target of the resolving client's own
Availability Zone, and a mount target's zone-specific name or address from any zone. The
scenario's waits all converge now: the file system and both zones' mount targets reach
`available`, both instances run and report SSM `PingStatus` `Online`, both sends are accepted,
both invocations reach a terminal status, and both node scripts mount the shared file system.

Still open, and filed as its own report —
`issues/things-that-do-not-work/20261123T134708Z-efs-2-net-new-causes-the-two-node.md`, whose
replay key (`…|_node_result#33|AssertionError|assert invocation["Status"] == "Success"`) is the
one that check now fails on: the per-node POSIX driver is a `python3` program, and the guest's
contained interpreter is handed only the program, its argv and its environment
(`services/service-com-amazonaws-ssm-amazonssm/src/state/guest_python.rs` passes
`file_systems: &[]`), so its `open`/`os.link`/`os.stat`/`os.rename`/`os.rmdir` under the mount
point reach no mounted filesystem. Closing that needs a file-system seam from a guest shell
session's NFS mounts into that interpreter, POSIX hard links with inode identity and `st_nlink`
in `services/common/src/posix_shell_volume.rs`, and waits that really pass for a cross-node
barrier.

