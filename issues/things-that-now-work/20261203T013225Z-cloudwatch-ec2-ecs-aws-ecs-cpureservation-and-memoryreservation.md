Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ec2__ecs.obs-ecs-3-reservation-metrics-match-registered-resources-and-pressure-exceeds-100
Issue-Key: cloudwatch__ec2__ecs.obs-ecs-3-reservation-metrics-match-registered-resources-and-pressure-exceeds-100|run#53|AssertionError|assert abs(dp[stat] - want) <= _TOLERANCE_PP, (
Issue-Commit: 06720cc9176dcfab55d7e94e285371c1b715f480

# cloudwatch__ec2__ecs: AWS/ECS CPUReservation and MemoryReservation are published as 0.0 Percent while a task is RUNNING on a registered container instance

> _Note: this issue was identified against the code base at commit `06720cc9176dcfab55d7e94e285371c1b715f480`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMetricStatistics

## Description
One net-new root cause.

Cause 1 of 1: the AWS/ECS cluster reservation metrics are published, but always as zero — they are not computed from the cluster's registered resources and its placed tasks' reservations.

AWS: for an EC2 capacity-provider cluster, AWS/ECS publishes CPUReservation and MemoryReservation once a minute under the ClusterName dimension as the share of the cluster's REGISTERED resources that placed tasks reserve, in Percent: reserved / registered * 100 summed over the cluster's ACTIVE container instances. With one RUNNING task reserving 256 units of memory on a container instance whose registeredResources report MEMORY = 1024, MemoryReservation Minimum and Maximum for a full steady minute are 25.0; CPUReservation is the same ratio for CPU. (Recorded behavior only — these are CloudWatch metrics, not modeled in Smithy; documented under "Available metrics and dimensions" for Amazon ECS.)

Emulator: the datapoint exists on the right minute with the right Unit, but every statistic is zero: {'Average': 0.0, 'Minimum': 0.0, 'Maximum': 0.0, 'Unit': 'Percent'}. The same run's ECS reads are consistent and non-zero — DescribeContainerInstances reports registeredResources with CPU and MEMORY above the task's request, and DescribeTasks reports the task lastStatus RUNNING on that container instance — so both sides of the ratio exist in the emulator's own state and are simply not used.

Why: these metrics are the only published measure of how loaded an ECS cluster is. Capacity-provider managed scaling and any customer target-tracking or alarm built on CPUReservation/MemoryReservation reads a permanently idle cluster, so it never scales out, never alarms, and a dashboard shows 0% utilisation for a cluster that is in fact fully reserved.

Fix: the ECS cluster metric publisher that emits AWS/ECS CPUReservation and MemoryReservation — it must compute each datapoint from the container instances' registeredResources and the reservations of the tasks placed on them, rather than emitting a constant 0.

Traces: cloudwatch__ec2__ecs.obs-ecs-3-reservation-metrics-match-registered-resources-and-pressure-exceeds-100.

## Evidence
Check cloudwatch__ec2__ecs.obs-ecs-3-reservation-metrics-match-registered-resources-and-pressure-exceeds-100:

Expected (AWS): MemoryReservation Minimum and Maximum == task reservation / registered memory * 100 (within 0.05 percentage points), and CPUReservation likewise, for a full minute that began after the task reached RUNNING.

Actual (emulator): AssertionError: MemoryReservation Minimum at 2026-12-03T01:05:00+00:00 is 0.0, expected 25.000 (task reserves 256 of registered 1024); datapoint {'Timestamp': datetime.datetime(2026, 12, 3, 1, 5, tzinfo=tzlocal()), 'Average': 0.0, 'Minimum': 0.0, 'Maximum': 0.0, 'Unit': 'Percent'}

256, 1024, 25.000 and the timestamp are this run's values; the requirement is that the published value equals the reserved/registered ratio the emulator's own ECS reads report.

## Steps to Reproduce
1. CreateCluster, register an ASG-backed capacity provider with managedScaling ENABLED at targetCapacity 100, and associate it with the cluster.
2. RegisterTaskDefinition with cpu=256, memory=256 and RunTask on the capacity provider; wait until managed scaling launches one container instance and the task reaches RUNNING on it.
3. DescribeContainerInstances and read registeredResources CPU and MEMORY (both above the task's request).
4. After a full minute that began once the task was RUNNING, call cloudwatch GetMetricStatistics for namespace AWS/ECS, metrics MemoryReservation and CPUReservation, dimension ClusterName=<cluster>, statistics Minimum/Maximum.
   AWS: each statistic equals task-reservation / registered * 100 (e.g. 256/1024 -> 25.0). Emulator: 0.0 for Average, Minimum and Maximum.

## Resolution note

The publisher was already computing the ratio from the cluster's own records; what it published was
a correct reading of a cluster whose only task had STOPPED. The task's essential container ran
nothing but a long `sleep`, and the wall clock this emulator lets ONE named wait spend was stated in
the seconds-long spans a client polling a standalone task is read over — so the container's program
ended, the host's capacity was released, and every minute of the series that closed after that
reported the idle cluster it then was. A container occupying a container instance's capacity is now
read over the PERIODS that capacity is published in instead (`state::hosted_capacity_wait_ceiling`),
so a task holds its share of its host for several closed minutes of the series, which is what a
client that has to wait for a period to close can read at all.

Beside it, a placement routed through a capacity provider whose managed scaling Amazon ECS runs is
now accepted and left waiting for capacity whenever no container instance of the cluster can take
THAT task, rather than only when the cluster holds none: a cluster whose hosts are full has nothing
to place the task on in the same way, and Amazon ECS answers both by adding capacity.

`services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/tests/all/hosted_capacity_holds_its_reservation.rs`
drives the published share end to end over a host the owner registered and a host managed scaling
acquired, with a Fargate task as the contrast;
`.../tests/all/launched_capacity_reservation_series.rs` pins the reading itself over the whole range
of waits; and `.../tests/all/full_host_parks_a_managed_scaling_placement.rs` pins the parked
placement and the failure a placement nothing will acquire capacity for still earns.
