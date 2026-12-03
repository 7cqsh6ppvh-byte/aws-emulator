Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-catalog-describe-instance-types-m6i-r4
Issue-Step: task#26
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-catalog-describe-instance-types-m6i-r4
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.ebsInfo.maximumEbsAttachments
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.ebsInfo.ebsOptimizedInfo.baselineBandwidthInMbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.ebsInfo.ebsOptimizedInfo.baselineThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.ebsInfo.ebsOptimizedInfo.maximumBandwidthInMbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.ebsInfo.ebsOptimizedInfo.maximumThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.trafficMirroringSupport
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.phcSupport
Issue-Related: 20261030T124526Z-ec2-describeinstancetypes-serves-a-synthesized-instance-type-catalog.md
Issue-Related: 20261202T035921Z-ec2-describeinstancetypes-catalog-rows-diverge-per-instance-family-absent.md
Issue-Commit: 7c29c764de29df06d2f08f51df1506e6892d6c23

# ec2 DescribeInstanceTypes m6i-r4 page rows are synthesized instead of carrying AWS catalog values

> _Note: this issue was identified against the code base at commit `7c29c764de29df06d2f08f51df1506e6892d6c23`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeInstanceTypes

## Description
Six net-new causes on one service (ec2), one per diverging step of the m6i-r4 catalog fixture. All six answer HTTP 200 with a well-formed DescribeInstanceTypesResponse, but the per-instance-type hardware facts are computed from the emulator's own heuristics rather than served from AWS's instance-type catalog, so individual members come back wrong. All six clusters report owned_by = [] and stub_path "" in the replay; open issues 20261030T124526Z-ec2-describeinstancetypes-serves-a-synthesized-instance-type-catalog.md, 20261202T035921Z-ec2-describeinstancetypes-catalog-rows-diverge-per-instance-family-absent.md and 20261120T225613Z-ec2-describeinstancetypes-c9gd-m6gd-and-m6i-r4-pages.md own OTHER steps of these fixtures but not these.
AWS (all causes): Smithy: DescribeInstanceTypes returns InstanceTypeInfo rows whose members are flat facts about the hardware — EbsOptimizedInfo.BaselineBandwidthInMbps/BaselineThroughputInMBps/MaximumBandwidthInMbps/MaximumThroughputInMBps/BaselineIops, EbsInfo.MaximumEbsAttachments, NetworkCardInfo.BaselineBandwidthInGbps/PeakBandwidthInGbps/NetworkPerformance/DefaultEnaQueueCountPerInterface, NetworkInfo.NetworkPerformance/TrafficMirroringSupport, VCpuInfo.DefaultCores/DefaultThreadsPerCore/ValidCores (a list of every selectable core count), PhcSupport. Each is a per-instance-type constant published by AWS, not a function of the type's size suffix.
Emulator (all causes): serves values derived by scaling/defaulting from the instance size, so the members below differ per row while the envelope and ordering are correct.
Why (all causes): capacity planners, instance-selection code and cost/throughput estimators read these numbers and pick different instance types against the emulator than against AWS; a client that configures CPU options from ValidCores is given a one-element list and cannot exercise core-count selection at all.
Fix (all causes): the DescribeInstanceTypes response builder / its instance-type catalog table — serve recorded per-type rows for these families instead of synthesizing members from the size suffix.

Cause 1 of 6 — step task#26: ebsInfo.maximumEbsAttachments expected 10, got 27.
Cause 2 of 6 — step task#27: ebsInfo.ebsOptimizedInfo.baselineBandwidthInMbps 8000 vs 10000, baselineThroughputInMBps 1000.0 vs 1250.0, maximumBandwidthInMbps 8000 vs 10000, maximumThroughputInMBps 1000.0 vs 1250.0, ebsInfo.maximumEbsAttachments 31 vs 27, processorInfo.sustainedClockSpeedInGhz 3.5 vs 4.4 (cluster also covers task#29).
Cause 3 of 6 — step task#30: networkInfo.networkCards.item.baselineBandwidthInGbps 25.0 vs 10.0, networkPerformance '25 Gigabit' vs '10 Gigabit', peakBandwidthInGbps 25.0 vs 10.0, networkInfo.networkPerformance '25 Gigabit' vs '10 Gigabit', networkInfo.trafficMirroringSupport 'supported' vs 'unsupported', phcSupport 'unsupported' vs 'supported'.
Cause 4 of 6 — step task#31: ebsInfo.maximumEbsAttachments 10 vs 27, networkInfo.trafficMirroringSupport 'supported' vs 'unsupported', phcSupport 'unsupported' vs 'supported', vCpuInfo.defaultCores 4 vs 8, vCpuInfo.defaultThreadsPerCore 2 vs 1.
Cause 5 of 6 — step task#32: ebsInfo.maximumEbsAttachments 10 vs 27, networkCards.item.defaultEnaQueueCountPerInterface 8 vs 32, networkInfo.trafficMirroringSupport 'supported' vs 'unsupported', phcSupport 'unsupported' vs 'supported'.
Cause 6 of 6 — step task#33: the ebsOptimizedInfo quartet (8000/1000.0/8000/1000.0 vs 10000/1250.0/10000/1250.0), maximumEbsAttachments 10 vs 27, defaultEnaQueueCountPerInterface 8 vs 32, trafficMirroringSupport and phcSupport inverted (cluster also covers task#34).
Traces: ec2-catalog-describe-instance-types-m6i-r4#task#26 (representative), #task#27, #task#30, #task#31, #task#32, #task#33.

## Evidence
All six clusters: service ec2, operation DescribeInstanceTypes, expected_status 200, actual_status 200, verdict mismatch, owned_by [], stub_path ""; divergence_key service=ec2|DescribeInstanceTypes|status=200->200 with the member paths below.
task#26: $.DescribeInstanceTypesResponse.instanceTypeSet.item.ebsInfo.maximumEbsAttachments expected '10', got '27'.
task#27 (affected also task#29): ebsInfo.ebsOptimizedInfo.baselineBandwidthInMbps expected '8000' got '10000'; baselineThroughputInMBps expected '1000.0' got '1250.0'; maximumBandwidthInMbps expected '8000' got '10000'; maximumThroughputInMBps expected '1000.0' got '1250.0'; ebsInfo.maximumEbsAttachments expected '31' got '27'; processorInfo.sustainedClockSpeedInGhz expected '3.5' got '4.4'.
task#30: networkInfo.networkCards.item.baselineBandwidthInGbps expected '25.0' got '10.0'; networkCards.item.networkPerformance expected '25 Gigabit' got '10 Gigabit'; networkCards.item.peakBandwidthInGbps expected '25.0' got '10.0'; networkInfo.networkPerformance expected '25 Gigabit' got '10 Gigabit'; networkInfo.trafficMirroringSupport expected 'supported' got 'unsupported'; phcSupport expected 'unsupported' got 'supported'.
task#31: ebsInfo.maximumEbsAttachments expected '10' got '27'; networkInfo.trafficMirroringSupport expected 'supported' got 'unsupported'; phcSupport expected 'unsupported' got 'supported'; vCpuInfo.defaultCores expected '4' got '8'; vCpuInfo.defaultThreadsPerCore expected '2' got '1'.
task#32: ebsInfo.maximumEbsAttachments expected '10' got '27'; networkCards.item.defaultEnaQueueCountPerInterface expected '8' got '32'; networkInfo.trafficMirroringSupport expected 'supported' got 'unsupported'; phcSupport expected 'unsupported' got 'supported'.
task#33 (affected also task#34): ebsOptimizedInfo.baselineBandwidthInMbps expected '8000' got '10000'; baselineThroughputInMBps expected '1000.0' got '1250.0'; maximumBandwidthInMbps expected '8000' got '10000'; maximumThroughputInMBps expected '1000.0' got '1250.0'; ebsInfo.maximumEbsAttachments expected '10' got '27'; networkCards.item.defaultEnaQueueCountPerInterface expected '8' got '32'; networkInfo.trafficMirroringSupport expected 'supported' got 'unsupported'; phcSupport expected 'unsupported' got 'supported'.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1 (replay_wire_corpus).
2. Replay fixture ec2-catalog-describe-instance-types-m6i-r4 and compare the DescribeInstanceTypes responses at steps task#26, task#27, task#30, task#31, task#32 and task#33 member-by-member against the recorded ones (ebsInfo, ebsOptimizedInfo, networkInfo/networkCards, vCpuInfo, phcSupport, processorInfo).
3. Each listed member path must equal the recorded AWS catalog value for that instance type.
