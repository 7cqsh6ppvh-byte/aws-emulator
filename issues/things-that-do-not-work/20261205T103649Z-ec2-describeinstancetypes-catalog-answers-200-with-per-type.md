Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-catalog-describe-instance-types-a1-c9g
Issue-Step: task#16
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-catalog-describe-instance-types-a1-c9g ec2-catalog-describe-instance-types-c9gd-m6gd ec2-catalog-describe-instance-types-m6i-r4
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c6in.24xlarge"].networkInfo.networkCards.item.additionalFlexibleNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c6in.8xlarge"].networkInfo.networkCards.item.additionalFlexibleNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8gn.48xlarge"].networkInfo.networkCards.item[*].additionalFlexibleNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8gn.48xlarge"].networkInfo.networkCards.item[*].baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8gn.48xlarge"].networkInfo.networkCards.item[*].defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8gn.48xlarge"].networkInfo.networkCards.item[*].maximumEnaQueueCount
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8gn.48xlarge"].networkInfo.networkCards.item[*].maximumEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8gn.48xlarge"].networkInfo.networkCards.item[*].networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8gn.48xlarge"].networkInfo.networkCards.item[*].peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8gn.48xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8gn.8xlarge"].networkInfo.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8gn.medium"].ebsInfo.ebsOptimizedInfo.baselineBandwidthInMbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8gn.medium"].ebsInfo.ebsOptimizedInfo.baselineThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.12xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.16xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.24xlarge"].networkInfo.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.24xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.24xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.2xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.32xlarge"].ebsInfo.maximumEbsAttachments
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.32xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.32xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.48xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.48xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.4xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.8xlarge"].networkInfo.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.8xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.96xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.96xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.large"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.metal-48xl"].ebsInfo.maximumEbsAttachments
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.metal-48xl"].supportedBootModes.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.metal-96xl"].supportedBootModes.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c8i.xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.12xlarge"].rebootMigrationSupport
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.16xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.16xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.16xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.16xlarge"].rebootMigrationSupport
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.16xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.24xlarge"].rebootMigrationSupport
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.2xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.2xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.2xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.2xlarge"].rebootMigrationSupport
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.48xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.4xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.4xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.4xlarge"].networkInfo.networkCards.item.maximumEnaQueueCount
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.4xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.4xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.4xlarge"].rebootMigrationSupport
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.8xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.8xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.8xlarge"].networkInfo.networkCards.item.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.8xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.8xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.8xlarge"].rebootMigrationSupport
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.large"].rebootMigrationSupport
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.medium"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.medium"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.medium"].networkInfo.networkCards.item.maximumEnaQueueCount
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.medium"].networkInfo.networkCards.item.maximumEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.medium"].rebootMigrationSupport
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9g.xlarge"].rebootMigrationSupport
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d2.2xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d2.4xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d2.8xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d2.xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d3.2xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d3.2xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d3.4xlarge"].networkInfo.networkCards.item.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d3.4xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d3.4xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d3.8xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d3.8xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d3.xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="d3.xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.12xlarge"].ebsInfo.ebsOptimizedInfo.baselineBandwidthInMbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.12xlarge"].ebsInfo.ebsOptimizedInfo.baselineIops
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.12xlarge"].ebsInfo.ebsOptimizedInfo.baselineThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.12xlarge"].ebsInfo.ebsOptimizedInfo.maximumBandwidthInMbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.12xlarge"].ebsInfo.ebsOptimizedInfo.maximumIops
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.12xlarge"].ebsInfo.ebsOptimizedInfo.maximumThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.12xlarge"].hibernationSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.12xlarge"].networkInfo.efaInfo
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.12xlarge"].networkInfo.efaSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.24xlarge"].hibernationSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.2xlarge"].ebsInfo.ebsOptimizedInfo.baselineThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.2xlarge"].vCpuInfo.validCores.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.3xlarge"].ebsInfo.ebsOptimizedInfo.baselineBandwidthInMbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.3xlarge"].ebsInfo.ebsOptimizedInfo.baselineIops
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.3xlarge"].ebsInfo.ebsOptimizedInfo.baselineThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.3xlarge"].vCpuInfo.validCores.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.6xlarge"].ebsInfo.ebsOptimizedInfo.baselineBandwidthInMbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.6xlarge"].ebsInfo.ebsOptimizedInfo.baselineIops
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.6xlarge"].ebsInfo.ebsOptimizedInfo.baselineThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.6xlarge"].ebsInfo.ebsOptimizedInfo.maximumBandwidthInMbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.6xlarge"].ebsInfo.ebsOptimizedInfo.maximumIops
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.6xlarge"].ebsInfo.ebsOptimizedInfo.maximumThroughputInMBps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.6xlarge"].hibernationSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.6xlarge"].vCpuInfo.validCores.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.metal"].ebsInfo.maximumEbsAttachments
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.metal"].hibernationSupported
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i3en.metal"].supportedBootModes.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item.networkInfo.enaSrdSupported
Issue-Related: 20261030T124526Z-ec2-describeinstancetypes-serves-a-synthesized-instance-type-catalog.md
Issue-Related: 20261120T225613Z-ec2-describeinstancetypes-c9gd-m6gd-and-m6i-r4-pages.md
Issue-Related: 20261121T161132Z-ec2-describeinstancetypes-rows-for-the-c8gb-d3-d3en.md
Issue-Related: 20261122T230953Z-ec2-describeinstancetypes-catalog-rows-are-emulator-derived-rather.md
Issue-Related: 20261123T015522Z-ec2-describeinstancetypes-serves-synthesized-instance-type-metadata-instead.md
Issue-Related: 20261129T051558Z-ec2-static-reference-catalogs-serve-synthesized-rows-instead.md
Issue-Related: 20261202T035921Z-ec2-describeinstancetypes-catalog-rows-diverge-per-instance-family-absent.md
Issue-Related: 20261203T142704Z-ec2-describeinstancetypes-m6i-r4-page-rows-are-synthesized.md
Issue-Related: 20261203T223512Z-ec2-describeinstancetypes-omits-gpuinfo-and-derives-accelerator-family.md
Issue-Commit: e3c68981c6f79650a15f25c308e3f813a54f4e8a

# ec2 DescribeInstanceTypes catalog answers 200 with per-type hardware facts synthesized from the instance-type name (8 causes)

> _Note: this issue was identified against the code base at commit `e3c68981c6f79650a15f25c308e3f813a54f4e8a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeInstanceTypes

## Description
DescribeInstanceTypes answers HTTP 200 with a well-formed InstanceTypeSet, but the per-type hardware facts in it are computed by the emulator from the instance type's name/size rather than taken from EC2's published instance-type catalog. Every cause below is the same defect surfacing on a different instance family: values that are a smooth function of size are produced where AWS publishes a per-type constant, modeled members that AWS always populates are omitted entirely, and boolean/enum capability flags are inverted. This is a data-fidelity defect in the catalog the handler serves, not a serialization defect: the XML envelope, element names and paging are all correct, so no status or error code is involved.

Shared Smithy grounding (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json): DescribeInstanceTypes output InstanceTypes -> InstanceTypeInfoList (xmlName instanceTypeSet); the operation models NO errors, so a 200 carrying wrong values is the only way this can fail. NetworkCardInfo members NetworkCardIndex/NetworkPerformance/MaximumNetworkInterfaces/AdditionalFlexibleNetworkInterfaces/BaselineBandwidthInGbps/PeakBandwidthInGbps/DefaultEnaQueueCountPerInterface/MaximumEnaQueueCount/MaximumEnaQueueCountPerInterface/InterfaceTypes; EbsOptimizedInfo members BaselineBandwidthInMbps/BaselineThroughputInMBps/BaselineIops/MaximumBandwidthInMbps/MaximumThroughputInMBps/MaximumIops; VCpuInfo.ValidCores -> CoreCountList (xmlName validCores); GpuInfo members Gpus + TotalGpuMemoryInMiB. The model states the member set and types but not the per-type values, so the expected values below are recorded behavior only, taken from the fixture's recorded AWS responses.

Severity is HIGH because the whole bundle is this one class: these values are what callers size instances, ENIs, ENA queues and EBS attachments against, and the response looks authoritative.

--- Cause 1 of 8: AdditionalFlexibleNetworkInterfaces is size-derived for the c6in family. Fixture ec2-catalog-describe-instance-types-a1-c9g step task#16.
AWS: recorded behavior only. NetworkCardInfo.AdditionalFlexibleNetworkInterfaces (Smithy: integer, xmlName additionalFlexibleNetworkInterfaces) is a per-type constant published by EC2; the recording has 2 for c6in.8xlarge and 9 for c6in.24xlarge - i.e. not monotonic in size.
Emulator: returns 4 for c6in.8xlarge and 1 for c6in.24xlarge, both 200 OK.
Why: a client that provisions flexible ENA queue interfaces from this number over-allocates on c6in.8xlarge and under-allocates on c6in.24xlarge, and the real AttachNetworkInterface would then refuse or leave capacity unused.
Fix: the DescribeInstanceTypes catalog data the operation's handler serves - the per-type network-card table - not its serializer.
Traces: ec2-catalog-describe-instance-types-a1-c9g#task#16.

--- Cause 2 of 8: the c8gn rows omit the ENA queue members and derive network-card bandwidth and interface limits. Fixture ec2-catalog-describe-instance-types-a1-c9g step task#27.
AWS: recorded behavior only. For the c8gn family the recording populates NetworkCardInfo.MaximumEnaQueueCount and MaximumEnaQueueCountPerInterface on every row (e.g. 192/64 for c8gn.12xlarge, 32/8 for c8gn.2xlarge), AdditionalFlexibleNetworkInterfaces (0), DefaultEnaQueueCountPerInterface (16 for c8gn.12xlarge), BaselineBandwidthInGbps (25.0 for c8gn.2xlarge) and NetworkInfo.MaximumNetworkInterfaces (10 for c8gn.8xlarge).
Emulator: omits additionalFlexibleNetworkInterfaces, maximumEnaQueueCount and maximumEnaQueueCountPerInterface entirely (member absent, not zero), and returns defaultEnaQueueCountPerInterface 8, baselineBandwidthInGbps 4.16 and maximumNetworkInterfaces 8.
Why: the omitted members are modeled on NetworkCardInfo, so an SDK deserializes them as absent/None and a caller that reads ENA queue capacity gets no value at all rather than the real limit; the bandwidth figure is a generic default instead of the family's 25 Gbps baseline.
Fix: the DescribeInstanceTypes catalog data - the per-type network-card table must carry all NetworkCardInfo members AWS populates, including the ENA queue counts.
Traces: ec2-catalog-describe-instance-types-a1-c9g#task#27.

--- Cause 3 of 8: the c8i rows omit ENA queue members and misreport EBS attachments, boot modes and processor features. Fixture ec2-catalog-describe-instance-types-a1-c9g step task#28.
AWS: recorded behavior only. The recording has c8i.metal-96xl with defaultEnaQueueCountPerInterface 32, maximumEnaQueueCount 1536, maximumEnaQueueCountPerInterface 128, additionalFlexibleNetworkInterfaces 0 and supportedBootModes containing only legacy-bios; c8i.32xlarge with ebsInfo.maximumEbsAttachments 88 and processorInfo.supportedFeatures containing both nested-virtualization and metal-compatibility.
Emulator: omits additionalFlexibleNetworkInterfaces/maximumEnaQueueCount/maximumEnaQueueCountPerInterface, returns defaultEnaQueueCountPerInterface 8, maximumEbsAttachments 64, supportedBootModes as both uefi and legacy-bios, and supportedFeatures as nested-virtualization alone.
Why: supportedBootModes and supportedFeatures are capability lists - advertising uefi where AWS does not makes a caller build an unlaunchable AMI configuration, and dropping metal-compatibility hides a capability that exists. The attachment limit is what a caller budgets EBS volumes against.
Fix: the DescribeInstanceTypes catalog data - the per-type EBS, boot-mode and processor-feature table.
Traces: ec2-catalog-describe-instance-types-a1-c9g#task#28.

--- Cause 4 of 8: the c9g rows derive EBS-optimized figures and invert capability flags. Fixture ec2-catalog-describe-instance-types-a1-c9g step task#34.
AWS: recorded behavior only. The recording has c9g.24xlarge ebsOptimizedInfo baseline/maximum bandwidth 36000 Mbps, IOPS 144000 and throughput 4500.0 MB/s; c9g.large baselineIops 3600 and rebootMigrationSupport supported; c9g.metal-48xl maximumEbsAttachments 79, efaInfo.maximumEfaInterfaces 1, nitroTpmSupport unsupported and rebootMigrationSupport unsupported.
Emulator: returns 36480/145920/4560.0 for c9g.24xlarge, baselineIops 3040 and rebootMigrationSupport unsupported for c9g.large, and maximumEbsAttachments 82, maximumEfaInterfaces 16, nitroTpmSupport supported, rebootMigrationSupport supported for c9g.metal-48xl.
Why: the EBS-optimized numbers are off by a small formula-shaped margin, which is exactly the kind of error that silently defeats a capacity calculation; the capability flags are inverted per row, so a caller enables reboot migration or NitroTPM on a type that does not support it (and vice versa).
Fix: the DescribeInstanceTypes catalog data - the per-type EbsOptimizedInfo, EfaInfo and capability-flag table.
Traces: ec2-catalog-describe-instance-types-a1-c9g#task#34.

--- Cause 5 of 8: the d2 rows collapse NetworkPerformance to one string and invert rebootMigrationSupport. Fixture ec2-catalog-describe-instance-types-c9gd-m6gd step task#2.
AWS: recorded behavior only. NetworkCardInfo.NetworkPerformance (Smithy: xmlName networkPerformance) is a per-type descriptor; the recording has Moderate for d2.xlarge, High for d2.2xlarge and d2.4xlarge, and 10 Gigabit for d2.8xlarge, with rebootMigrationSupport unsupported on all four.
Emulator: returns the single string 'Up to 10 Gigabit' for every d2 size and rebootMigrationSupport supported on all four.
Why: NetworkPerformance is the field tooling and capacity planners display and parse; one constant string for a whole family erases the per-size distinction AWS publishes, and the inverted flag makes a caller attempt reboot migration on a family that does not support it.
Fix: the DescribeInstanceTypes catalog data - the per-type NetworkPerformance string and rebootMigrationSupport flag.
Traces: ec2-catalog-describe-instance-types-c9gd-m6gd#task#2.

--- Cause 6 of 8: the d3 rows enumerate validCores as 1..N instead of AWS's core list, and derive ENA queue and network values. Fixture ec2-catalog-describe-instance-types-c9gd-m6gd step task#3.
AWS: recorded behavior only. VCpuInfo.ValidCores (Smithy: CoreCountList, xmlName validCores) is the list of configurable core counts; the recording for d3.8xlarge is 2,4,6,8,10,12,14,16 (step 2, ending at the type's core count), with defaultEnaQueueCountPerInterface 32, networkPerformance '25 Gigabit' and rebootMigrationSupport unsupported.
Emulator: returns validCores 1,2,3,4,5,6,7,8 plus extra trailing entries (9, 10, ...) past the end of AWS's list, defaultEnaQueueCountPerInterface 8, networkPerformance 'Up to 25 Gigabit' and rebootMigrationSupport supported.
Why: validCores is validated against on RunInstances CpuOptions - a caller that picks a core count from this list gets a value AWS rejects, and the list's real step is lost.
Fix: the DescribeInstanceTypes catalog data - the per-type VCpuInfo.ValidCores list must be the published core list, not a 1..N enumeration.
Traces: ec2-catalog-describe-instance-types-c9gd-m6gd#task#3.

--- Cause 7 of 8: the i3en rows carry recomputed bandwidth, ENA queue and EBS-optimized baselines. Fixture ec2-catalog-describe-instance-types-c9gd-m6gd step task#20.
AWS: recorded behavior only. The recording has i3en.xlarge baselineBandwidthInGbps 4.2 and defaultEnaQueueCountPerInterface 8, i3en.large baselineBandwidthInGbps 2.1 and defaultEnaQueueCountPerInterface 8, and i3en.3xlarge ebsOptimizedInfo baselineBandwidthInMbps 3800, baselineIops 15000, baselineThroughputInMBps 475.0, defaultEnaQueueCountPerInterface 32 and validCores starting 2,4,6.
Emulator: returns baselineBandwidthInGbps 4.16 / 2.08, defaultEnaQueueCountPerInterface 4 / 2 / 8, and ebsOptimizedInfo 3460 / 18000 / 432.6 for i3en.3xlarge, with validCores 1,2,3.
Why: the bandwidth values are the per-size linear interpolation rather than AWS's published rounded figures, and the IOPS figure is larger than the real one, so a caller provisioning to this ceiling exceeds what the instance type actually delivers.
Fix: the DescribeInstanceTypes catalog data - the per-type network-card bandwidth, ENA queue and EbsOptimizedInfo table.
Traces: ec2-catalog-describe-instance-types-c9gd-m6gd#task#20.

--- Cause 8 of 8: an accelerator row omits GpuInfo entirely and derives host, storage, network-card and processor facts. Fixture ec2-catalog-describe-instance-types-m6i-r4 step task#39.
AWS: recorded behavior only. The recorded row carries gpuInfo with gpus (count 8, manufacturer NVIDIA, name H200, memoryInfo.sizeInMiB 144384, gpuPartitionSize 1.0, logicalGpuCount 8, workloadSet ml-ai) and totalGpuMemoryInMiB 1155072; dedicatedHostsSupported false; ebsInfo.attachmentLimitType dedicated with maximumEbsAttachments 64 and ebsOptimizedInfo 80000 Mbps / 260000 IOPS / 10000.0 MB/s; instanceStorageInfo disks count 8, sizeInGB 3800, totalSizeInGB 30400.
Emulator: omits gpuInfo entirely (member absent), and returns dedicatedHostsSupported true, attachmentLimitType shared, maximumEbsAttachments 14, ebsOptimizedInfo 40800 / 180000 / 5100.0, instanceStorageInfo disks count 13, sizeInGB 1846, totalSizeInGB 23998, together with a wrong networkCards list length and per-card facts and wrong processorInfo.manufacturer and sustainedClockSpeedInGhz.
Why: GpuInfo is how a caller discovers the accelerator at all - omitting it makes an accelerated instance type look like a CPU-only one, so GPU-aware scheduling and ML tooling filter it out; dedicatedHostsSupported and attachmentLimitType are inverted, which changes placement and EBS-attachment decisions.
Fix: the DescribeInstanceTypes catalog data - the per-type GpuInfo, InstanceStorageInfo, EbsInfo, NetworkCardInfo and ProcessorInfo entries must come from EC2's published data for the type.
Traces: ec2-catalog-describe-instance-types-m6i-r4#task#39.

Related open issues (none of them carries the replay key for any of the 8 causes above, so none covers them): 20261030T124526Z-ec2-describeinstancetypes-serves-a-synthesized-instance-type-catalog.md, 20261108T233403Z-ec2-describeinstancetypes-catalog-reports-synthesized-attributes-and-omits.md, 20261112T231741Z-ec2-describeinstancetypes-catalog-rows-are-synthesized-from-a.md, 20261117T072456Z-ec2-describeinstancetypes-a1-c9g-page-rows-carry-formula.md, 20261120T225613Z-ec2-describeinstancetypes-c9gd-m6gd-and-m6i-r4-pages.md, 20261203T142704Z-ec2-describeinstancetypes-c9gd-m6gd-page-rows-are-synthesized.md, 20261203T142704Z-ec2-describeinstancetypes-m6i-r4-page-rows-are-synthesized.md, 20261203T235133Z-ec2-describeinstancetypes-catalog-rows-are-size-derived-instead.md. They describe the same component in general terms; this issue binds 8 specific unowned clusters to it.

Scope note for the fixer: this replay found 61 unowned DescribeInstanceTypes divergence clusters across the three ec2-catalog-describe-instance-types-* fixtures (a1-c9g, c9gd-m6gd, m6i-r4). The 8 causes bundled here are the ones this issue's pointer covers; after fixing the catalog, re-replay ALL steps of those three fixtures, not only the 8 named here, because the remaining clusters are further families of the same table.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 4304 steps, 3832 passed, 462 mismatched, score 89.0%, emulator_up=true (/__admin/health 200), bootstrap_signal=false. 317 divergence clusters, all service=ec2; 61 are unowned and not stub-blocked and every one of them is DescribeInstanceTypes on a ec2-catalog-describe-instance-types-* fixture. Expected vs actual, per bundled cause:

1) a1-c9g#task#16 - expected 200, got 200. $...item[instanceType="c6in.8xlarge"].networkInfo.networkCards.item.additionalFlexibleNetworkInterfaces: expected '2', got '4'. $...item[instanceType="c6in.24xlarge"]...additionalFlexibleNetworkInterfaces: expected '9', got '1'.

2) a1-c9g#task#27 - expected 200, got 200. c8gn.12xlarge: additionalFlexibleNetworkInterfaces expected '0', got None (member missing); defaultEnaQueueCountPerInterface expected '16', got '8'; maximumEnaQueueCount expected '192', got None; maximumEnaQueueCountPerInterface expected '64', got None. c8gn.2xlarge: baselineBandwidthInGbps expected '25.0', got '4.16'; maximumEnaQueueCount expected '32', got None; maximumEnaQueueCountPerInterface expected '8', got None. c8gn.8xlarge: networkInfo.maximumNetworkInterfaces expected '10', got '8'; maximumEnaQueueCount expected '128', got None.

3) a1-c9g#task#28 - expected 200, got 200. c8i.metal-96xl: additionalFlexibleNetworkInterfaces expected '0', got None; defaultEnaQueueCountPerInterface expected '32', got '8'; maximumEnaQueueCount expected '1536', got None; maximumEnaQueueCountPerInterface expected '128', got None; supportedBootModes.item expected 'legacy-bios', got ['uefi', 'legacy-bios']. c8i.32xlarge: ebsInfo.maximumEbsAttachments expected '88', got '64'; defaultEnaQueueCountPerInterface expected '16', got '8'; maximumEnaQueueCount expected '512', got None; processorInfo.supportedFeatures.item expected ['nested-virtualization', 'metal-compatibility'], got 'nested-virtualization'.

4) a1-c9g#task#34 - expected 200, got 200. c9g.large: ebsOptimizedInfo.baselineIops expected '3600', got '3040'; rebootMigrationSupport expected 'supported', got 'unsupported'. c9g.metal-48xl: ebsInfo.maximumEbsAttachments expected '79', got '82'; networkInfo.efaInfo.maximumEfaInterfaces expected '1', got '16'; nitroTpmSupport expected 'unsupported', got 'supported'; rebootMigrationSupport expected 'unsupported', got 'supported'. c9g.24xlarge: ebsOptimizedInfo baselineBandwidthInMbps expected '36000', got '36480'; baselineIops expected '144000', got '145920'; baselineThroughputInMBps expected '4500.0', got '4560.0'; maximumBandwidthInMbps expected '36000', got '36480'; maximumIops expected '144000', got '145920'.

5) c9gd-m6gd#task#2 - expected 200, got 200. d2.xlarge: networkCards.item.networkPerformance expected 'Moderate', got 'Up to 10 Gigabit'; rebootMigrationSupport expected 'unsupported', got 'supported'. d2.2xlarge and d2.4xlarge: networkPerformance expected 'High', got 'Up to 10 Gigabit'; rebootMigrationSupport expected 'unsupported', got 'supported'. d2.8xlarge: networkPerformance expected '10 Gigabit', got 'Up to 10 Gigabit'; rebootMigrationSupport expected 'unsupported', got 'supported'.

6) c9gd-m6gd#task#3 - expected 200, got 200. d3.8xlarge: defaultEnaQueueCountPerInterface expected '32', got '8'; networkPerformance expected '25 Gigabit', got 'Up to 25 Gigabit'; rebootMigrationSupport expected 'unsupported', got 'supported'; vCpuInfo.validCores.item[0..7] expected '2','4','6','8','10','12','14','16', got '1','2','3','4','5','6','7','8'; validCores.item[8] and item[9] extra (expected None, got '9', ...). Same shape of divergence on d3.xlarge, d3.2xlarge and d3.4xlarge.

7) c9gd-m6gd#task#20 - expected 200, got 200. i3en.xlarge: networkCards.item.baselineBandwidthInGbps expected '4.2', got '4.16'; defaultEnaQueueCountPerInterface expected '8', got '4'. i3en.large: baselineBandwidthInGbps expected '2.1', got '2.08'; defaultEnaQueueCountPerInterface expected '8', got '2'. i3en.3xlarge: ebsOptimizedInfo.baselineBandwidthInMbps expected '3800', got '3460'; baselineIops expected '15000', got '18000'; baselineThroughputInMBps expected '475.0', got '432.6'; defaultEnaQueueCountPerInterface expected '32', got '8'; validCores.item[0..2] expected '2','4','6', got '1','2','3'.

8) m6i-r4#task#39 - expected 200, got 200. dedicatedHostsSupported expected 'false', got 'true'; ebsInfo.attachmentLimitType expected 'dedicated', got 'shared'; ebsInfo.ebsOptimizedInfo baselineBandwidthInMbps/maximumBandwidthInMbps expected '80000', got '40800'; baselineIops/maximumIops expected '260000', got '180000'; baselineThroughputInMBps/maximumThroughputInMBps expected '10000.0', got '5100.0'; ebsInfo.maximumEbsAttachments expected '64', got '14'; gpuInfo expected {'gpus': {'item': {'count': '8', 'gpuPartitionSize': '1.0', 'logicalGpuCount': '8', 'manufacturer': 'NVIDIA', 'memoryInfo': {'sizeInMiB': '144384'}, 'name': 'H200', 'workloadSet': {'item': 'ml-ai'}}}, 'totalGpuMemoryInMiB': '1155072'}, got None (member missing); instanceStorageInfo.disks.item.count expected '8', got '13'; disks.item.sizeInGB expected '3800', got '1846'; totalSizeInGB expected '30400', got '23998'; plus divergences on memoryInfo.sizeInMiB, networkInfo.efaInfo.maximumEfaInterfaces, enaSrdSupported, encryptionInTransitSupported, ipv4AddressesPerSecondaryInterface, maximumNetworkInterfaces, networkCards.item[0..31] (baselineBandwidthInGbps, defaultEnaQueueCountPerInterface, maximumNetworkInterfaces, networkPerformance, peakBandwidthInGbps), processorInfo.manufacturer, processorInfo.sustainedClockSpeedInGhz, rebootMigrationSupport and vCpuInfo.validCores.item[0..95].

No HTTP status or error code diverges on any of these: every one is a 200 whose body carries wrong or missing values. Smithy models no errors for DescribeInstanceTypes, and all of the divergent members (NetworkCardInfo.*, EbsOptimizedInfo.*, VCpuInfo.ValidCores, GpuInfo.*) are modeled members of InstanceTypeInfo, so the omissions are absent modeled members rather than an optional-field choice.

## Steps to Reproduce
1. Clone the repo and build/boot the emulator from this checkout (health: /__admin/health returns 200).
2. Replay trace set simparity-wire-aws-v1.
3. Representative cause: replay fixture ec2-catalog-describe-instance-types-a1-c9g and look at step task#16 - DescribeInstanceTypes returns 200, and $.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c6in.8xlarge"].networkInfo.networkCards.item.additionalFlexibleNetworkInterfaces is '4' where the recording has '2', while the c6in.24xlarge row is '1' where the recording has '9'.
4. The other seven bundled causes: replay ec2-catalog-describe-instance-types-a1-c9g steps task#27, task#28 and task#34; ec2-catalog-describe-instance-types-c9gd-m6gd steps task#2, task#3 and task#20; and ec2-catalog-describe-instance-types-m6i-r4 step task#39. Each returns 200 with the per-member divergences listed under Evidence.
5. Shortcut to see the pattern without a replay: call DescribeInstanceTypes for two sizes in one family (e.g. d2.xlarge and d2.8xlarge) and compare networkCards.item.networkPerformance - the emulator returns the same string for both, where AWS publishes 'Moderate' and '10 Gigabit' respectively. Likewise request an accelerated type from the m6i-r4 page and observe that gpuInfo is absent from the response.
6. After fixing the catalog, re-replay every step of all three ec2-catalog-describe-instance-types-* fixtures: 61 unowned DescribeInstanceTypes clusters come from this one table and only 8 are named here.
