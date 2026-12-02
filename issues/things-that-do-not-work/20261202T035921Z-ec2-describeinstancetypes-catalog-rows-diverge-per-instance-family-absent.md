Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-catalog-describe-instance-types-a1-c9g
Issue-Step: task#10
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-catalog-describe-instance-types-a1-c9g ec2-catalog-describe-instance-types-c9gd-m6gd
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c6a.12xlarge"].hibernationSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c6a.12xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c6a.24xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c6a.48xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c7g.xlarge"].ebsInfo.ebsOptimizedInfo.baselineThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.processorInfo.sustainedClockSpeedInGhz
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.12xlarge"].gpuInfo.gpus.item.workloadSet.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.12xlarge"].vCpuInfo.validCores.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.16xlarge"].gpuInfo.gpus.item.workloadSet.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.16xlarge"].vCpuInfo.validCores.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.24xlarge"].dedicatedHostsSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.24xlarge"].gpuInfo.gpus.item.workloadSet.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.24xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.24xlarge"].vCpuInfo.validCores.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.2xlarge"].ebsInfo.ebsOptimizedInfo.baselineBandwidthInMbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.2xlarge"].ebsInfo.ebsOptimizedInfo.baselineIops
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.2xlarge"].ebsInfo.ebsOptimizedInfo.baselineThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.2xlarge"].gpuInfo.gpus.item.workloadSet.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.2xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.48xlarge"].dedicatedHostsSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.48xlarge"].gpuInfo.gpus.item.workloadSet.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.48xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.48xlarge"].vCpuInfo.validCores.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.4xlarge"].gpuInfo.gpus.item.workloadSet.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.4xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.8xlarge"].gpuInfo.gpus.item.workloadSet.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.8xlarge"].vCpuInfo.validCores.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.xlarge"].ebsInfo.ebsOptimizedInfo.baselineBandwidthInMbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.xlarge"].ebsInfo.ebsOptimizedInfo.baselineIops
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.xlarge"].ebsInfo.ebsOptimizedInfo.baselineThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.xlarge"].gpuInfo.gpus.item.workloadSet.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g6.xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].dedicatedHostsSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].gpuInfo.gpus.item.count
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].gpuInfo.gpus.item.logicalGpuCount
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].gpuInfo.totalGpuMemoryInMiB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.ipv4AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.ipv6AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.networkCards.item.additionalFlexibleNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.networkCards.item.maximumEnaQueueCount
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.networkCards.item.maximumEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.networkCards.item.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.12xlarge"].networkInfo.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].dedicatedHostsSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.ipv4AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.ipv6AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.networkCards.item.additionalFlexibleNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.networkCards.item.maximumEnaQueueCount
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.networkCards.item.maximumEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.networkCards.item.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.24xlarge"].networkInfo.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.2xlarge"].instanceStorageInfo.disks.item.sizeInGB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.2xlarge"].instanceStorageInfo.totalSizeInGB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.2xlarge"].networkInfo.ipv4AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.2xlarge"].networkInfo.ipv6AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.2xlarge"].networkInfo.networkCards.item.additionalFlexibleNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.2xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.2xlarge"].networkInfo.networkCards.item.maximumEnaQueueCount
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.2xlarge"].networkInfo.networkCards.item.maximumEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.2xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.2xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.2xlarge"].networkInfo.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.48xlarge"].dedicatedHostsSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.48xlarge"].networkInfo.efaInfo.maximumEfaInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.48xlarge"].networkInfo.ipv4AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.48xlarge"].networkInfo.ipv6AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.48xlarge"].networkInfo.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.48xlarge"].networkInfo.networkCards.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.48xlarge"].networkInfo.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.48xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.4xlarge"].instanceStorageInfo.disks.item.sizeInGB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.4xlarge"].instanceStorageInfo.totalSizeInGB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.4xlarge"].networkInfo.ipv4AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.4xlarge"].networkInfo.ipv6AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.4xlarge"].networkInfo.networkCards.item.additionalFlexibleNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.4xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.4xlarge"].networkInfo.networkCards.item.maximumEnaQueueCount
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.4xlarge"].networkInfo.networkCards.item.maximumEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.4xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.4xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.4xlarge"].networkInfo.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].instanceStorageInfo.disks.item.sizeInGB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].instanceStorageInfo.totalSizeInGB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].networkInfo.ipv4AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].networkInfo.ipv6AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].networkInfo.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].networkInfo.networkCards.item.additionalFlexibleNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].networkInfo.networkCards.item.maximumEnaQueueCount
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].networkInfo.networkCards.item.maximumEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].networkInfo.networkCards.item.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="g7.8xlarge"].networkInfo.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.gpuInfo.gpus.item.count
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.gpuInfo.gpus.item.gpuPartitionSize
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.gpuInfo.gpus.item.memoryInfo.sizeInMiB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.gpuInfo.gpus.item.workloadSet.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.gpuInfo.totalGpuMemoryInMiB
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.12xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.12xlarge"].networkInfo.networkCards.item.interfaceTypeSet.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.24xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.2xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.2xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.2xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.3xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.3xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.3xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.6xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.large"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.large"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.large"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.large"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.metal"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Related: 20261030T124526Z-ec2-describeinstancetypes-serves-a-synthesized-instance-type-catalog.md
Issue-Related: 20261106T072955Z-ec2-describeinstancetypes-serves-an-emulator-authored-instance-type.md
Issue-Commit: 97617084dc08820c199a20ca08f1c2c17ed2605b

# DescribeInstanceTypes catalog rows diverge per instance family: absent types, collapsed validCores, wrong GPU/EBS/network attributes

> _Note: this issue was identified against the code base at commit `97617084dc08820c199a20ca08f1c2c17ed2605b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeInstanceTypes

## Description
The emulator's static instance-type catalog (the table DescribeInstanceTypes reads) diverges from the attributes AWS publishes. All ten causes below are net-new replay keys: the open issues 20261128T004145Z-ec2-describeinstancetypes-catalog-omits-ena-queue-members-and.md and 20261130T131753Z-ec2-describeinstancetypes-serves-a-synthesized-instance-type-catalog-16c302.md describe the same family but carry none of these keys, so none of these steps is exercised by them. 10 causes.

Cause 1 of 10 — collapsed vCpuInfo.validCores and a wrong hibernation flag on the c6a family (fixture ec2-catalog-describe-instance-types-a1-c9g, step task#10).
AWS: Smithy VCpuInfo.ValidCores targets CoreCountList (xmlName validCores) — a LIST of every core count the type can be configured with, serialized as repeated <item> members; InstanceTypeInfo.hibernationSupported is a boolean that is false for the c6a sizes in the recording. Recorded behavior: c6a.24xlarge -> [4,6,8,10,12,14,16,32,48], c6a.48xlarge -> [8,12,16,20,24,28,32,64,96], c6a.12xlarge -> [1,2,3,4,5,6,7,8,16,24] and hibernationSupported false.
Emulator: serves a single scalar for validCores (type_mismatch: got '48', '96', '24' — one value, not the list) and hibernationSupported 'true' for c6a.12xlarge. Status 200 both sides.
Why: a client enumerating configurable core counts (CPU-options / optimize-CPU flows) sees exactly one legal core count instead of the full set, and a hibernation-capable launch is planned against a type that does not support it.
Fix: the DescribeInstanceTypes instance-type catalog data table and the vCpuInfo serializer (validCores must emit the whole CoreCountList).

Cause 2 of 10 — derived EBS baseline throughput is rounded differently (fixture ec2-catalog-describe-instance-types-a1-c9g, step task#18).
AWS: recorded behavior only — c7g.xlarge ebsInfo.ebsOptimizedInfo.baselineThroughputInMBps is 156.25039999999998, i.e. the value AWS publishes, derived from the baseline bandwidth at full double precision.
Emulator: 156.25.
Why: callers that compare published baseline throughput against AWS's catalog (capacity planning, golden-file tests) see a value AWS never returns for that type.
Fix: the instance-type catalog data table / the ebsOptimizedInfo derivation in the DescribeInstanceTypes handler.

Cause 3 of 10 — scalar platform attributes wrong on the c9gd/m6gd query (fixture ec2-catalog-describe-instance-types-c9gd-m6gd, step task#5).
AWS: recorded behavior only — autoRecoverySupported false, networkInfo.networkCards.item.defaultEnaQueueCountPerInterface 32, nitroTpmSupport 'unsupported', processorInfo.sustainedClockSpeedInGhz 2.5.
Emulator: autoRecoverySupported 'true', defaultEnaQueueCountPerInterface '8', nitroTpmSupport 'supported', sustainedClockSpeedInGhz '3.5'.
Why: feature gating on simplified auto-recovery, NitroTPM and ENA queue sizing picks the wrong type.
Fix: the instance-type catalog data table.

Cause 4 of 10 — the queried instance types are absent from the catalog entirely (fixture ec2-catalog-describe-instance-types-c9gd-m6gd, step task#7).
AWS: a DescribeInstanceTypes call naming existing types returns one instanceTypeSet item per type (the recording asserts items[0]..items[6], e.g. a NVIDIA T4 GPU type with gpuInfo.gpus.item.name 'T4', instanceStorageInfo and networkInfo populated).
Emulator: instanceTypeSet comes back without those items (missing for items[0]..items[6]) while still answering 200.
Why: a client that discovers types before launching gets an empty/short set and concludes the type does not exist in the Region.
Fix: the instance-type catalog data table (rows for the requested families must exist).

Cause 5 of 10 — g6 family GPU, network-card and validCores attributes wrong (fixture ec2-catalog-describe-instance-types-c9gd-m6gd, step task#10).
AWS: recorded behavior only — g6.* gpuInfo.gpus.item.workloadSet contains both 'ml-ai' and 'graphics'; g6.4xlarge networkCards.item.baselineBandwidthInGbps 10.0; g6.24xlarge dedicatedHostsSupported true, defaultEnaQueueCountPerInterface 16, validCores [6,12,18,24,30,36,42,...] (multiples of the core-per-socket step).
Emulator: workloadSet second entry missing, baselineBandwidthInGbps '2.08', dedicatedHostsSupported 'false', defaultEnaQueueCountPerInterface '8', validCores enumerated as 1,2,3,4,5,6,7,... .
Why: GPU workload selection, dedicated-host placement and core-count validation are all decided from these fields, so a correct AWS request is planned as illegal (or an illegal one as legal).
Fix: the instance-type catalog data table and the validCores derivation.

Cause 6 of 10 — a second absent-rows query (fixture ec2-catalog-describe-instance-types-c9gd-m6gd, step task#12).
AWS: items[0]..items[3] are returned for the requested types (an L4-GPU family with ebsInfo.attachmentLimitType 'dedicated', maximumEbsAttachments 32).
Emulator: those items are missing from instanceTypeSet (200 with the rows absent).
Why: same as cause 4 — type discovery reports types AWS has as non-existent.
Fix: the instance-type catalog data table.

Cause 7 of 10 — g7 family storage/network limits wrong and ENA queue members omitted (fixture ec2-catalog-describe-instance-types-c9gd-m6gd, step task#13).
AWS: recorded behavior only — g7.8xlarge instanceStorageInfo.disks.item.sizeInGB and totalSizeInGB 930, networkInfo.ipv4AddressesPerInterface and ipv6AddressesPerInterface 64, maximumNetworkInterfaces 10, networkCards.item.additionalFlexibleNetworkInterfaces 0, maximumEnaQueueCount 80, maximumEnaQueueCountPerInterface 32, baselineBandwidthInGbps 100.0, networkPerformance '100 Gigabit'.
Emulator: sizeInGB/totalSizeInGB '1900', ipv4/ipv6AddressesPerInterface '30', maximumNetworkInterfaces '8', the three ENA-queue/flexible-interface members absent, baselineBandwidthInGbps '4.16', networkPerformance 'Up to 10 Gigabit'.
Why: ENI/secondary-IP capacity planning and ENA queue configuration read these members; absent members are read as unsupported.
Fix: the instance-type catalog data table and the networkCards serializer (members must be emitted when the catalog has them).

Cause 8 of 10 — a third absent-rows query (fixture ec2-catalog-describe-instance-types-c9gd-m6gd, step task#14).
AWS: items[0]..items[5] returned for the requested types (an 'RTX PRO Server 6000' GPU family, 98304 MiB GPU memory, 1900 GB NVMe).
Emulator: those instanceTypeSet items are missing.
Why: same as causes 4 and 6.
Fix: the instance-type catalog data table.

Cause 9 of 10 — GPU partitioning and clock/network strings wrong on a single-type query (fixture ec2-catalog-describe-instance-types-c9gd-m6gd, step task#16).
AWS: recorded behavior only — gpuInfo.gpus.item.count 0, gpuPartitionSize 0.5, gpu memoryInfo.sizeInMiB 11444, totalGpuMemoryInMiB 11444, workloadSet first entry 'graphics', networkPerformance 'Up to 25 Gigabit' (both networkInfo.networkPerformance and the network card's), processorInfo.sustainedClockSpeedInGhz 3.4.
Emulator: count '1', gpuPartitionSize '1.0', memory '22888' (both places), workloadSet entry missing, networkPerformance '25 Gigabit', sustainedClockSpeedInGhz '3.6'.
Why: fractional-GPU (partitioned) types are reported as whole-GPU types with double the memory, and the burstable 'Up to N Gigabit' wording is replaced by a sustained figure.
Fix: the instance-type catalog data table.

Cause 10 of 10 — i3en family EBS/storage/network figures wrong (fixture ec2-catalog-describe-instance-types-c9gd-m6gd, step task#20).
AWS: recorded behavior only — i3en.xlarge ebsOptimizedInfo.baselineBandwidthInMbps 1153, baselineThroughputInMBps 144.2, maximumIops 20000, hibernationSupported true, instanceStorageInfo sizeInGB/totalSizeInGB 2500, networkCards.item.baselineBandwidthInGbps 4.2, defaultEnaQueueCountPerInterface 8, networkPerformance 'Up to 25 Gigabit', peakBandwidthInGbps 25.0 (the cluster also covers i3en.large/2xlarge/3xlarge/6xlarge/12xlarge/24xlarge/metal with the same classes of field).
Emulator: 1150, 143.75, 18750, hibernationSupported 'false', 950, 4.16, 4, 'Up to 10 Gigabit', 10.0.
Why: storage-dense i3en types are described with a quarter of their NVMe capacity and half their network ceiling, and hibernation support is denied.
Fix: the instance-type catalog data table.

Traces: see Issue-Trace/Issue-Step for cause 1 and trace_ids for causes 2-10.

## Evidence
Cause 1 (ec2-catalog-describe-instance-types-a1-c9g#task#10, 200 vs 200): $...item[instanceType="c6a.24xlarge"].vCpuInfo.validCores.item type_mismatch (expected ['4','6','8','10','12','14','16','32','48'], got '48'); c6a.48xlarge expected ['8','12','16','20','24','28','32','64','96'], got '96'; c6a.12xlarge expected ['1','2','3','4','5','6','7','8','16','24'], got '24'; c6a.12xlarge.hibernationSupported expected 'false', got 'true'.
Cause 2 (#task#18): c7g.xlarge ebsInfo.ebsOptimizedInfo.baselineThroughputInMBps expected '156.25039999999998', got '156.25'.
Cause 3 (c9gd-m6gd#task#5): autoRecoverySupported expected 'false' got 'true'; networkCards.item.defaultEnaQueueCountPerInterface expected '32' got '8'; nitroTpmSupport expected 'unsupported' got 'supported'; processorInfo.sustainedClockSpeedInGhz expected '2.5' got '3.5'.
Cause 4 (c9gd-m6gd#task#7): instanceTypeSet.item[0]..item[6] missing (expected full InstanceTypeInfo rows incl. gpuInfo T4/16384 MiB, got None).
Cause 5 (c9gd-m6gd#task#10): g6.4xlarge gpus.item.workloadSet.item[1] missing (expected 'graphics'); g6.4xlarge networkCards.item.baselineBandwidthInGbps expected '10.0' got '2.08'; g6.24xlarge dedicatedHostsSupported expected 'true' got 'false'; g6.24xlarge defaultEnaQueueCountPerInterface expected '16' got '8'; g6.24xlarge validCores.item[0..7] expected 6,12,18,24,30,36,42,... got 1,2,3,4,5,6,7,...
Cause 6 (c9gd-m6gd#task#12): instanceTypeSet.item[0]..item[3] missing.
Cause 7 (c9gd-m6gd#task#13): g7.8xlarge instanceStorageInfo.disks.item.sizeInGB/totalSizeInGB expected '930' got '1900'; networkInfo.ipv4AddressesPerInterface and ipv6AddressesPerInterface expected '64' got '30'; maximumNetworkInterfaces expected '10' got '8'; networkCards.item.additionalFlexibleNetworkInterfaces expected '0' got None; maximumEnaQueueCount expected '80' got None; maximumEnaQueueCountPerInterface expected '32' got None; baselineBandwidthInGbps expected '100.0' got '4.16'; networkPerformance expected '100 Gigabit' got 'Up to 10 Gigabit'.
Cause 8 (c9gd-m6gd#task#14): instanceTypeSet.item[0]..item[5] missing.
Cause 9 (c9gd-m6gd#task#16): gpus.item.count expected '0' got '1'; gpuPartitionSize expected '0.5' got '1.0'; gpu memoryInfo.sizeInMiB and totalGpuMemoryInMiB expected '11444' got '22888'; workloadSet.item[0] expected 'graphics' got None; networkCards.item.networkPerformance and networkInfo.networkPerformance expected 'Up to 25 Gigabit' got '25 Gigabit'; sustainedClockSpeedInGhz expected '3.4' got '3.6'.
Cause 10 (c9gd-m6gd#task#20): i3en.xlarge baselineBandwidthInMbps expected '1153' got '1150'; baselineThroughputInMBps expected '144.2' got '143.75'; maximumIops expected '20000' got '18750'; hibernationSupported expected 'true' got 'false'; instanceStorageInfo sizeInGB/totalSizeInGB expected '2500' got '950'; networkCards baselineBandwidthInGbps expected '4.2' got '4.16'; defaultEnaQueueCountPerInterface expected '8' got '4'; networkPerformance expected 'Up to 25 Gigabit' got 'Up to 10 Gigabit'; peakBandwidthInGbps expected '25.0' got '10.0'.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture ec2-catalog-describe-instance-types-a1-c9g step task#10 — a DescribeInstanceTypes call naming c6a sizes: validCores comes back as one scalar instead of the CoreCountList and c6a.12xlarge.hibernationSupported is true.
3. Replay ec2-catalog-describe-instance-types-a1-c9g#task#18 and ec2-catalog-describe-instance-types-c9gd-m6gd steps task#5, task#7, task#10, task#12, task#13, task#14, task#16, task#20 for the other nine causes (absent instanceTypeSet rows in task#7/#12/#14; wrong scalar attributes elsewhere).
4. Compare each response's instanceTypeSet item against the fixture's recorded response.
