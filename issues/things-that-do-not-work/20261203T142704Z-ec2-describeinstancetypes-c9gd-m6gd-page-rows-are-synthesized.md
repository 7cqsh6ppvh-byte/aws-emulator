Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-catalog-describe-instance-types-c9gd-m6gd
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-catalog-describe-instance-types-c9gd-m6gd
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9gd.16xlarge"].networkInfo.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9gd.16xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9gd.2xlarge"].networkInfo.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9gd.48xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9gd.4xlarge"].networkInfo.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9gd.8xlarge"].networkInfo.maximumNetworkInterfaces
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9gd.8xlarge"].networkInfo.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9gd.medium"].networkInfo.ipv4AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9gd.medium"].networkInfo.ipv6AddressesPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="c9gd.xlarge"].ebsInfo.ebsOptimizedInfo.baselineIops
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.12xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.12xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.12xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.18xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.18xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.18xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.24xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.24xlarge"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.24xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.2xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.2xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.3xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.3xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.48xlarge"].networkInfo.networkCards.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.48xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.48xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.6xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.large"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.large"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.metal-24xl"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.metal-24xl"].networkInfo.networkCards.item.networkPerformance
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.metal-48xl"].networkInfo.networkCards.item[*]
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i7ie.xlarge"].processorInfo.supportedFeatures.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.12xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.12xlarge"].networkInfo.networkCards.item.peakBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.16xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.24xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.24xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.2xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.48xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.48xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.48xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.4xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.8xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.large"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.metal-24xl"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.metal-24xl"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.metal-48xl"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.metal-48xl"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="i8g.xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6a.12xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6a.16xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6a.24xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6a.2xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6a.32xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6a.48xlarge"].vCpuInfo.validCores.item
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6a.4xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6a.large"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6a.xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6g.2xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6g.4xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6g.large"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6g.large"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6g.medium"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6g.medium"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6g.xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps
Issue-Key: ec2|DescribeInstanceTypes|2xx->2xx|$.DescribeInstanceTypesResponse.instanceTypeSet.item[instanceType="m6g.xlarge"].networkInfo.networkCards.item.defaultEnaQueueCountPerInterface
Issue-Related: 20261130T131753Z-ec2-describeinstancetypes-serves-a-synthesized-instance-type-catalog-16c302.md
Issue-Commit: 7c29c764de29df06d2f08f51df1506e6892d6c23

# ec2 DescribeInstanceTypes c9gd-m6gd page rows are synthesized instead of carrying AWS catalog values

> _Note: this issue was identified against the code base at commit `7c29c764de29df06d2f08f51df1506e6892d6c23`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeInstanceTypes

## Description
Five net-new causes on one service (ec2), one per diverging step of the c9gd-m6gd catalog fixture. Same fault as the m6i-r4 page but different rows and different members, including members the emulator omits entirely. All five clusters report owned_by = [] and stub_path ""; the open issues 20261030T124526Z-ec2-describeinstancetypes-serves-a-synthesized-instance-type-catalog.md and 20261120T225613Z-ec2-describeinstancetypes-c9gd-m6gd-and-m6i-r4-pages.md own other steps of this fixture, not these.
AWS (all causes): Smithy: DescribeInstanceTypes rows carry NetworkCardInfo.AdditionalFlexibleNetworkInterfaces, MaximumEnaQueueCount, MaximumEnaQueueCountPerInterface, DefaultEnaQueueCountPerInterface, BaselineBandwidthInGbps, PeakBandwidthInGbps, NetworkPerformance and MaximumNetworkInterfaces; NetworkInfo.Ipv4AddressesPerInterface/Ipv6AddressesPerInterface/MaximumNetworkInterfaces/NetworkPerformance; EbsOptimizedInfo.BaselineIops/BaselineThroughputInMBps; VCpuInfo.ValidCores (the full list of selectable core counts); ProcessorInfo.SupportedFeatures (a list); AutoRecoverySupported, NitroTpmSupport, RebootMigrationSupport. Every one is a per-instance-type published constant, and the ENA-queue members are present on these Nitro families. Where AWS publishes a burstable network figure the NetworkPerformance string is the 'Up to <n> Gigabit' form.
Emulator (all causes): synthesizes the row from the size suffix, omits the flexible-ENA/queue members on these families, collapses VCpuInfo.ValidCores and ProcessorInfo.SupportedFeatures to a single scalar instead of a list, and inverts the boolean/enum capability flags.
Why (all causes): a client reading maximumEnaQueueCount / additionalFlexibleNetworkInterfaces finds the member absent and cannot plan ENA queues at all; one that iterates ValidCores or SupportedFeatures gets a scalar where a list is required and either crashes on the type or sees exactly one option; capability flags (autoRecoverySupported, nitroTpmSupport, rebootMigrationSupport) read the wrong way round, so feature gating is inverted.
Fix (all causes): the DescribeInstanceTypes response builder / its instance-type catalog table and the list serializers for validCores and processorInfo.supportedFeatures — serve recorded per-type rows (including the ENA-queue members) and always serialize those members as lists.

Cause 1 of 5 — step task#1 (c9gd family): networkCards.item.additionalFlexibleNetworkInterfaces, maximumEnaQueueCount and maximumEnaQueueCountPerInterface missing entirely; defaultEnaQueueCountPerInterface, baselineBandwidthInGbps, networkPerformance, peakBandwidthInGbps, ipv4/ipv6AddressesPerInterface, maximumNetworkInterfaces, ebsOptimizedInfo.baselineIops and vCpuInfo.validCores wrong; autoRecoverySupported 'false' vs 'true', nitroTpmSupport and rebootMigrationSupport 'unsupported' vs 'supported'.
Cause 2 of 5 — step task#24 (i7ie family): processorInfo.supportedFeatures.item served as the scalar 'nested-virtualization' where AWS lists ['nested-virtualization','metal-compatibility']; baselineBandwidthInGbps per size wrong (e.g. 2.083 vs 0.26, 8.333 vs 1.04); defaultEnaQueueCountPerInterface 16 vs 8; networkPerformance 'Up to 75 Gigabit' served as '75 Gigabit'.
Cause 3 of 5 — step task#25 (i8g family): networkCards.item.baselineBandwidthInGbps wrong for every size (e.g. 56.25 vs 12.5, 37.5 vs 8.33, 100.0 vs 25.0), defaultEnaQueueCountPerInterface 16/32 vs 8, peakBandwidthInGbps 28.125 vs 28.12, vCpuInfo.validCores wrong.
Cause 4 of 5 — step task#42 (m6a family): vCpuInfo.validCores.item collapsed to the single top core count where AWS lists every selectable value; networkCards.item.baselineBandwidthInGbps wrong per size (e.g. 0.781 vs 0.26, 1.562 vs 0.52, 3.125 vs 1.04, 6.25 vs 2.08).
Cause 5 of 5 — step task#43 (m6g family): networkCards.item.baselineBandwidthInGbps wrong per size (0.5 vs 0.39, 0.75 vs 0.78, 1.25 vs 1.56, 2.5 vs 3.12, 5.0 vs 6.25) and defaultEnaQueueCountPerInterface 8 vs 2/4.
Traces: ec2-catalog-describe-instance-types-c9gd-m6gd#task#1 (representative), #task#24, #task#25, #task#42, #task#43.

## Evidence
All five clusters: service ec2, operation DescribeInstanceTypes, expected_status 200, actual_status 200, verdict mismatch, owned_by [], stub_path "".
task#1: item[instanceType="c9gd.metal-48xl"].autoRecoverySupported expected 'false' got 'true'; .nitroTpmSupport expected 'unsupported' got 'supported'; .rebootMigrationSupport expected 'unsupported' got 'supported'; item["c9gd.24xlarge"].networkInfo.networkCards.item.additionalFlexibleNetworkInterfaces expected '0' got None (missing); .defaultEnaQueueCountPerInterface expected '16' got '8'; .maximumEnaQueueCount expected '384' got None; .maximumEnaQueueCountPerInterface expected '128' got None; item["c9gd.xlarge"].ebsInfo.ebsOptimizedInfo.baselineIops expected '6000' got '6080'; item["c9gd.xlarge"].networkInfo.networkCards.item.baselineBandwidthInGbps expected '2.1' got '0.52'; plus the same member family across c9gd.medium/large/2xlarge/4xlarge/8xlarge/12xlarge/16xlarge/48xlarge (networkPerformance, peakBandwidthInGbps, maximumNetworkInterfaces, ipv4AddressesPerInterface, ipv6AddressesPerInterface, vCpuInfo.validCores.item).
task#24: item["i7ie.*"].processorInfo.supportedFeatures.item type_mismatch expected ['nested-virtualization','metal-compatibility'] got 'nested-virtualization'; item["i7ie.large"].networkInfo.networkCards.item.baselineBandwidthInGbps expected '2.083' got '0.26'; item["i7ie.2xlarge"] same member expected '8.333' got '1.04'; item["i7ie.18xlarge"].networkCards.item.defaultEnaQueueCountPerInterface expected '16' got '8' and networkPerformance expected 'Up to 75 Gigabit' got '75 Gigabit'; item["i7ie.metal-24xl"] networkPerformance expected 'Up to 100 Gi...' ; item["i7ie.48xlarge"].networkInfo.networkCards.item[0]/[1] and vCpuInfo.validCores.item also diverge.
task#25: item["i8g.24xlarge"].networkCards.item.baselineBandwidthInGbps expected '56.25' got '12.5' and defaultEnaQueueCountPerInterface expected '16' got '8'; item["i8g.metal-24xl"] expected '56.25' got '12.5' / '32' got '8'; item["i8g.16xlarge"] expected '37.5' got '8.33'; item["i8g.12xlarge"] expected '28.125' got '6.25' and peakBandwidthInGbps expected '28.125' got '28.12'; item["i8g.metal-48xl"] expected '100.0' got '25.0' / '32' got '8'; item["i8g.8xlarge"] expected '25.0' got '4.16'; plus i8g.large/xlarge/2xlarge/4xlarge/48xlarge and vCpuInfo.validCores.item.
task#42: item["m6a.12xlarge"].vCpuInfo.validCores.item type_mismatch expected ['1','2','3','4','5','6','7','8','16','24'] got '24'; item["m6a.48xlarge"] expected ['8','12','16','20','24','28','32','64','96'] got '96'; item["m6a.32xlarge"] expected ['8','12','16','20','24','28','32','64'] got '64'; item["m6a.24xlarge"] expected ['4','6','8','10','12','14','16','32','48'] got '48'; item["m6a.16xlarge"] expected ['4','6','8','10','12','14','16','32'] got '32'; item["m6a.large"].networkCards.item.baselineBandwidthInGbps expected '0.781' got '0.26'; m6a.xlarge expected '1.562' got '0.52'; m6a.2xlarge expected '3.125' got '1.04'; m6a.4xlarge expected '6.25' got '2.08'.
task#43: item["m6g.medium"].networkCards.item.baselineBandwidthInGbps expected '0.5' got '0.39' and defaultEnaQueueCountPerInterface expected '8' got '2'; m6g.large expected '0.75' got '0.78' and '8' got '2'; m6g.xlarge expected '1.25' got '1.56' and '8' got '4'; m6g.2xlarge expected '2.5' got '3.12'; m6g.4xlarge expected '5.0' got '6.25'.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1 (replay_wire_corpus).
2. Replay fixture ec2-catalog-describe-instance-types-c9gd-m6gd and compare the DescribeInstanceTypes responses at steps task#1, task#24, task#25, task#42 and task#43 member-by-member against the recorded rows.
3. Check specifically that networkCards.item carries additionalFlexibleNetworkInterfaces, maximumEnaQueueCount and maximumEnaQueueCountPerInterface, that vCpuInfo.validCores and processorInfo.supportedFeatures serialize as lists, and that autoRecoverySupported / nitroTpmSupport / rebootMigrationSupport match the recorded values.
