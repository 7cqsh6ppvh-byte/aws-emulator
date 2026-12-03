Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-catalog-describe-instance-types-m6i-r4
Issue-Step: task#36
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-catalog-describe-instance-types-m6i-r4 ec2-catalog-describe-instance-types-r9g-z1d
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.ebsInfo.ebsOptimizedInfo.baselineIops
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.ebsInfo.ebsOptimizedInfo.maximumIops
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.instanceStorageInfo.disks.item.count
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.instanceStorageInfo.disks.item.sizeInGB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.instanceStorageInfo.totalSizeInGB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.efaInfo.maximumEfaInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.networkCards.item[*].baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.networkCards.item[*].defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.networkCards.item[*].maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.networkCards.item[*].networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.networkCards.item[*].peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.rebootMigrationSupport
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.vCpuInfo.validCores.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.dedicatedHostsSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="p5.48xlarge"].networkInfo.networkCards.item[*].defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="p5.48xlarge"].networkInfo.networkCards.item[*].networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="p5.48xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="p5.4xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="trn1.2xlarge"].instanceStorageInfo.disks.item.sizeInGB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="trn1.2xlarge"].instanceStorageInfo.totalSizeInGB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="trn1.32xlarge"].networkInfo.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="trn1.32xlarge"].networkInfo.networkCards.item[*].baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="trn1.32xlarge"].networkInfo.networkCards.item[*].defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="trn1.32xlarge"].networkInfo.networkCards.item[*].maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="trn1.32xlarge"].networkInfo.networkCards.item[*].networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="trn1.32xlarge"].networkInfo.networkCards.item[*].peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="trn1.32xlarge"].networkInfo.networkPerformance
Issue-Related: 20261030T124526Z-ec2-describeinstancetypes-serves-a-synthesized-instance-type-catalog.md
Issue-Related: 20261202T035921Z-ec2-describeinstancetypes-catalog-rows-diverge-per-instance-family-absent.md
Issue-Related: 20261203T142704Z-ec2-describeinstancetypes-m6i-r4-page-rows-are-synthesized.md
Issue-Commit: fda28f3dd3639e3dff21cc0d82d353c2b43db885

# ec2 DescribeInstanceTypes omits gpuInfo and derives accelerator-family network-card facts (5 causes)

> _Note: this issue was identified against the code base at commit `fda28f3dd3639e3dff21cc0d82d353c2b43db885`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeInstanceTypes

## Description
Five net-new DescribeInstanceTypes divergence clusters on accelerator and high-bandwidth instance families. All five answer 200/200: the status and envelope are right, the per-type catalog content is not. The emulator derives accelerator and network-card attributes from the instance-type NAME/size rather than serving EC2's published per-type values, and it drops the gpuInfo element altogether for GPU types.

AWS (Smithy, services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json): InstanceTypeInfo carries GpuInfo (xmlName gpuInfo) with members gpus (GpuDeviceInfoList) and totalGpuMemoryInMiB; NetworkInfo carries networkCards (NetworkCardInfo) whose members are networkCardIndex, networkPerformance, maximumNetworkInterfaces, baselineBandwidthInGbps, peakBandwidthInGbps, defaultEnaQueueCountPerInterface, maximumEnaQueueCountPerInterface; EbsInfo carries ebsOptimizedInfo (baselineBandwidthInMbps, baselineIops, baselineThroughputInMBps, maximumBandwidthInMbps, maximumIops, maximumThroughputInMBps). The model defines the members but carries no per-type hardware data, so the VALUES are recorded behavior only: each cause below quotes the recorded AWS response for that page against what the emulator served. A GPU instance type MUST carry gpuInfo, and a multi-card type MUST report PER-CARD performance (each card's own bandwidth), not the instance aggregate.

Cause 1 of 5 — fixture ec2-catalog-describe-instance-types-m6i-r4, step task#36. AWS: the row for the 8x NVIDIA A100 40 GiB type carries gpuInfo = {gpus.item {count 8, manufacturer NVIDIA, name A100, memoryInfo.sizeInMiB 40960, gpuPartitionSize 1.0, logicalGpuCount 8, workloadSet.item ml-ai}, totalGpuMemoryInMiB 327680}, ebsInfo.attachmentLimitType 'dedicated', ebsOptimizedInfo baseline/maximum bandwidth 19000 Mbps, iops 80000, throughput 2375.0 MB/s, maximumEbsAttachments 28, instanceStorageInfo 8 disks of 1000 GB totalling 8000 GB, networkInfo.efaInfo.maximumEfaInterfaces 4. Emulator: gpuInfo missing entirely (got None); attachmentLimitType 'shared'; 20400 Mbps / 90000 iops / 2550.0 MB/s; maximumEbsAttachments 20; 7 disks of 1714 GB totalling 11998 GB; maximumEfaInterfaces 1. Also diverging in this row: networkInfo.maximumNetworkInterfaces, the four networkCards entries, networkPerformance, nitroTpmSupport, processorInfo.sustainedClockSpeedInGhz, rebootMigrationSupport, supportedBootModes and the whole vCpuInfo.validCores list.

Cause 2 of 5 — fixture ec2-catalog-describe-instance-types-m6i-r4, step task#37. AWS: the 80 GiB A100 variant carries gpuInfo with memoryInfo.sizeInMiB 81920 and totalGpuMemoryInMiB 655360, dedicatedHostsSupported 'false', attachmentLimitType 'dedicated', ebsOptimizedInfo 19000/80000/2375.0, maximumEbsAttachments 28, 8x1000 GB instance store, efa maximumEfaInterfaces 4. Emulator: gpuInfo missing; dedicatedHostsSupported 'true'; 'shared'; 20400/90000/2550.0; 20; 7x1714 GB (11998 total); plus networkInfo.encryptionInTransitSupported, the network-card ladder, nitroTpmSupport, supportedBootModes and validCores all derived.

Cause 3 of 5 — fixture ec2-catalog-describe-instance-types-m6i-r4, step task#38. AWS: p5.48xlarge reports 32 network cards, each with networkPerformance '100 Gigabit' and defaultEnaQueueCountPerInterface 32 (per-card figures). Emulator: every one of the 32 cards reports networkPerformance '3200 Gigabit' — the instance aggregate copied into each card — and defaultEnaQueueCountPerInterface 8; p5.4xlarge's card queue count and p5.48xlarge's vCpuInfo.validCores list diverge the same way.

Cause 4 of 5 — fixture ec2-catalog-describe-instance-types-m6i-r4, step task#41. AWS: the row reports networkInfo.maximumNetworkInterfaces 32, eight network cards each with baselineBandwidthInGbps 200.0, peakBandwidthInGbps 200.0, networkPerformance '200 Gigabit', maximumNetworkInterfaces 4 and defaultEnaQueueCountPerInterface 32, dedicatedHostsSupported 'false', and networkInfo.ipv4AddressesPerSecondaryInterface present (0). Emulator: maximumNetworkInterfaces 15; each card 12.5/12.5 Gbps, '12.5 Gigabit', per-card maximumNetworkInterfaces 1, queue count 8; dedicatedHostsSupported 'true'; ipv4AddressesPerSecondaryInterface absent; trafficMirroringSupport, sustainedClockSpeedInGhz, rebootMigrationSupport and validCores also derived.

Cause 5 of 5 — fixture ec2-catalog-describe-instance-types-r9g-z1d, step task#9. AWS: trn1.32xlarge reports networkInfo.maximumNetworkInterfaces 40 and eight network cards each with baselineBandwidthInGbps 100.0, peakBandwidthInGbps 100.0, networkPerformance '100 Gigabit', maximumNetworkInterfaces 5 and defaultEnaQueueCountPerInterface 32. Emulator: maximumNetworkInterfaces 15; each card 800.0/800.0 Gbps and '800 Gigabit' (the 8x100 aggregate pushed onto every card), per-card maximumNetworkInterfaces 1, queue count 8; trn1.2xlarge's instanceStorageInfo disk sizeInGB and totalSizeInGB diverge too.

Why: clients size workloads from this catalog. A GPU type with no gpuInfo makes accelerator discovery (schedulers, ML launch tooling, Nitro/EFA placement logic) conclude the type has no GPUs at all, and per-card bandwidth that is really the instance aggregate (or 1/64th of it) makes multi-card ENA/EFA placement and interface-count planning wrong in both directions. maximumNetworkInterfaces 15 for a 32- or 40-interface type makes legitimate ENI attachment plans look impossible.

Fix: the DescribeInstanceTypes read path in the ec2 service crate — the instance-type catalog that its handler serves (services/service-com-amazonaws-ec2-amazonec2/src/ops/describe_instance_types.rs and the shared instance-type data it reads). The rows must come from EC2's published per-type catalog, including gpuInfo for accelerator types and per-card (not aggregate) networkCards figures, instead of being computed from the type name and size.

Traces: ec2-catalog-describe-instance-types-m6i-r4#task#36 (representative), #task#37, #task#38, #task#41, ec2-catalog-describe-instance-types-r9g-z1d#task#9. Related open issues describe the same family of synthesized catalog rows but do not carry these replay keys: 20261203T142704Z-ec2-describeinstancetypes-m6i-r4-page-rows-are-synthesized.md, 20261202T035921Z-ec2-describeinstancetypes-catalog-rows-diverge-per-instance-family-absent.md, 20261124T114924Z-ec2-describeinstancetypes-validcores-ena-queue-counts-and-efa.md.

## Evidence
Replay of simparity-wire-aws-v1 (4304 steps, 470 mismatched). All five clusters are verdict=mismatch with expected_status 200 and actual_status 200 — only the body diverges.

ec2-catalog-describe-instance-types-m6i-r4 # task#36:
  $.DescribeInstanceTypesResponse.instanceTypeSet.item.gpuInfo: missing (expected {'gpus': {'item': {'count': '8', 'gpuPartitionSize': '1.0', 'logicalGpuCount': '8', 'manufacturer': 'NVIDIA', 'memoryInfo': {'sizeInMiB': '40960'}, 'name': 'A100', 'workloadSet': {'item': 'ml-ai'}}}, 'totalGpuMemoryInMiB': '327680'}, got None)
  ...ebsInfo.attachmentLimitType: expected 'dedicated', got 'shared'
  ...ebsInfo.ebsOptimizedInfo.baselineBandwidthInMbps: expected '19000', got '20400'
  ...ebsInfo.ebsOptimizedInfo.baselineIops: expected '80000', got '90000'
  ...ebsInfo.ebsOptimizedInfo.maximumThroughputInMBps: expected '2375.0', got '2550.0'
  ...ebsInfo.maximumEbsAttachments: expected '28', got '20'
  ...instanceStorageInfo.disks.item.count: expected '8', got '7'; sizeInGB: expected '1000', got '1714'; totalSizeInGB: expected '8000', got '11998'
  ...networkInfo.efaInfo.maximumEfaInterfaces: expected '4', got '1'

ec2-catalog-describe-instance-types-m6i-r4 # task#37:
  ...gpuInfo: missing (expected totalGpuMemoryInMiB '655360', gpus.item.memoryInfo.sizeInMiB '81920', name 'A100', count '8', got None)
  ...dedicatedHostsSupported: expected 'false', got 'true'

ec2-catalog-describe-instance-types-m6i-r4 # task#38 (p5.48xlarge):
  ...networkInfo.networkCards.item[0..31].networkPerformance: expected '100 Gigabit', got '3200 Gigabit'
  ...networkInfo.networkCards.item[0..31].defaultEnaQueueCountPerInterface: expected '32', got '8'

ec2-catalog-describe-instance-types-m6i-r4 # task#41:
  ...networkInfo.maximumNetworkInterfaces: expected '32', got '15'
  ...networkInfo.networkCards.item[0..7].baselineBandwidthInGbps / peakBandwidthInGbps: expected '200.0', got '12.5'
  ...networkInfo.networkCards.item[0..7].networkPerformance: expected '200 Gigabit', got '12.5 Gigabit'
  ...networkInfo.networkCards.item[0..7].maximumNetworkInterfaces: expected '4', got '1'
  ...networkInfo.ipv4AddressesPerSecondaryInterface: missing (expected '0', got None)

ec2-catalog-describe-instance-types-r9g-z1d # task#9 (trn1.32xlarge):
  ...networkInfo.maximumNetworkInterfaces: expected '40', got '15'
  ...networkInfo.networkCards.item[0..7].baselineBandwidthInGbps / peakBandwidthInGbps: expected '100.0', got '800.0'
  ...networkInfo.networkCards.item[0..7].networkPerformance: expected '100 Gigabit', got '800 Gigabit'
  ...networkInfo.networkCards.item[0..7].defaultEnaQueueCountPerInterface: expected '32', got '8'

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the simparity-wire-aws-v1 wire corpus.
2. Replay fixture ec2-catalog-describe-instance-types-m6i-r4 and compare step task#36 (also task#37, task#38, task#41): each issues DescribeInstanceTypes for a page of instance types and compares the returned instanceTypeSet rows against the recorded AWS response.
3. Replay fixture ec2-catalog-describe-instance-types-r9g-z1d step task#9 for the trn1 rows.
4. Observe HTTP 200 in every case with body divergences: gpuInfo absent for the A100 types, per-card networkCards bandwidth/performance/queue counts and maximumNetworkInterfaces derived from the type name, and EBS-optimized / instance-store figures computed rather than served from EC2's catalog.
