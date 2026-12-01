# Operations — service-com-amazonaws-ec2-amazonec2 (MonitorInstances … WithdrawByoipCidr)

The tail of this service's operation contract, continued from `../OPERATIONS.md`:
every bound operation whose name sorts from `MonitorInstances` onwards, with the same
per-operation entries — the input members, the output members, and the errors it declares —
read the same way the root file's "Wire protocol" section describes.

Split out of `../OPERATIONS.md` so neither file runs past the project's length limit; the
root file holds the wire protocol, the reading key and every operation before this one, and
links here.

## MonitorInstances

- **Input:** `InstanceIds` (list<string>, required), `MetricCategoryIds` (list<string>), `DryRun` (boolean)
- **Output:** `InstanceMonitorings` (list<InstanceMonitoring>)
- **Errors:** (none)

## MoveAddressToVpc

- **Input:** `DryRun` (boolean), `PublicIp` (string, required)
- **Output:** `AllocationId` (string), `Status` (Status, one of: InClassic | InVpc | MoveInProgress)
- **Errors:** (none)

## MoveByoipCidrToIpam

- **Input:** `DryRun` (boolean), `Cidr` (string, required), `IpamPoolId` (string, required), `IpamPoolOwner` (string, required)
- **Output:** `ByoipCidr` (ByoipCidr)
- **Errors:** (none)

## MoveCapacityReservationInstances

- **Input:** `DryRun` (boolean), `ClientToken` (string, @idempotencyToken), `SourceCapacityReservationId` (string, required), `DestinationCapacityReservationId` (string, required), `InstanceCount` (integer, required)
- **Output:** `SourceCapacityReservation` (CapacityReservation), `DestinationCapacityReservation` (CapacityReservation), `InstanceCount` (integer)
- **Errors:** (none)

## ProvisionByoipCidr

- **Input:** `Cidr` (string, required), `CidrAuthorizationContext` (CidrAuthorizationContext), `PubliclyAdvertisable` (boolean), `Description` (string), `DryRun` (boolean), `PoolTagSpecifications` (list<TagSpecification>), `MultiRegion` (boolean), `NetworkBorderGroup` (string)
- **Output:** `ByoipCidr` (ByoipCidr)
- **Errors:** (none)

## ProvisionIpamByoasn

- **Input:** `DryRun` (boolean), `IpamId` (string, required), `Asn` (string, required), `AsnAuthorizationContext` (AsnAuthorizationContext, required)
- **Output:** `Byoasn` (Byoasn)
- **Errors:** (none)

## ProvisionIpamPoolCidr

- **Input:** `DryRun` (boolean), `IpamPoolId` (string, required), `Cidr` (string), `CidrAuthorizationContext` (IpamCidrAuthorizationContext), `NetmaskLength` (integer), `ClientToken` (string, @idempotencyToken), `VerificationMethod` (VerificationMethod, one of: dns-token | remarks-x509), `IpamExternalResourceVerificationTokenId` (string)
- **Output:** `IpamPoolCidr` (IpamPoolCidr)
- **Errors:** (none)

## ProvisionPublicIpv4PoolCidr

- **Input:** `DryRun` (boolean), `IpamPoolId` (string, required), `PoolId` (string, required), `NetmaskLength` (integer, required), `NetworkBorderGroup` (string)
- **Output:** `PoolId` (string), `PoolAddressRange` (PublicIpv4PoolRange)
- **Errors:** (none)

## PurchaseCapacityBlock

- **Input:** `DryRun` (boolean), `TagSpecifications` (list<TagSpecification>), `CapacityBlockOfferingId` (string, required), `InstancePlatform` (CapacityReservationInstancePlatform, one of: Linux with SQL Server Enterprise | Linux with SQL Server Standard | Linux with SQL Server Web | Linux/UNIX | RHEL with HA | RHEL with HA and SQL Server Enterprise | RHEL with HA and SQL Server Standard | RHEL with SQL Server Enterprise | …, required)
- **Output:** `CapacityReservation` (CapacityReservation), `CapacityBlocks` (list<CapacityBlock>), `CapacityReservations` (list<CapacityReservation>)
- **Errors:** (none)

## PurchaseCapacityBlockExtension

- **Input:** `CapacityBlockExtensionOfferingId` (string, required), `CapacityReservationId` (string, required), `DryRun` (boolean)
- **Output:** `CapacityBlockExtensions` (list<CapacityBlockExtension>)
- **Errors:** (none)

## PurchaseHostReservation

- **Input:** `ClientToken` (string), `CurrencyCode` (CurrencyCodeValues, one of: USD), `HostIdSet` (list<string>, required), `LimitPrice` (string), `OfferingId` (string, required), `TagSpecifications` (list<TagSpecification>)
- **Output:** `ClientToken` (string), `CurrencyCode` (CurrencyCodeValues, one of: USD), `Purchase` (list<Purchase>), `TotalHourlyPrice` (string), `TotalUpfrontPrice` (string)
- **Errors:** (none)

## PurchaseReservedInstancesOffering

- **Input:** `InstanceCount` (integer, required), `ReservedInstancesOfferingId` (string, required), `PurchaseTime` (timestamp), `DryRun` (boolean), `LimitPrice` (ReservedInstanceLimitPrice)
- **Output:** `ReservedInstancesId` (string)
- **Errors:** (none)

## PurchaseScheduledInstances

- **Input:** `ClientToken` (string, @idempotencyToken), `DryRun` (boolean), `PurchaseRequests` (list<PurchaseRequest>, len 1.., required)
- **Output:** `ScheduledInstanceSet` (list<ScheduledInstance>)
- **Errors:** (none)

## RebootInstances

- **Input:** `InstanceIds` (list<string>, required), `DryRun` (boolean)
- **Output:** (no members)
- **Errors:** (none)

## RegisterImage

- **Input:** `ImageLocation` (string), `BillingProducts` (list<string>), `BootMode` (BootModeValues, one of: legacy-bios | uefi | uefi-preferred), `TpmSupport` (TpmSupportValues, one of: v2.0), `UefiData` (string, len 0..64000), `ImdsSupport` (ImdsSupportValues, one of: v2.0), `TagSpecifications` (list<TagSpecification>), `DryRun` (boolean), `Name` (string, len 3..128, required), `Description` (string, len 0..255), `Architecture` (ArchitectureValues, one of: arm64 | arm64_mac | i386 | x86_64 | x86_64_mac), `KernelId` (string), `RamdiskId` (string), `RootDeviceName` (string), `BlockDeviceMappings` (list<BlockDeviceMapping>), `VirtualizationType` (string), `SriovNetSupport` (string), `EnaSupport` (boolean)
- **Output:** `ImageId` (string)
- **Errors:** (none)

## RegisterInstanceEventNotificationAttributes

- **Input:** `DryRun` (boolean), `InstanceTagAttribute` (RegisterInstanceTagAttributeRequest, required)
- **Output:** `InstanceTagAttribute` (InstanceTagNotificationAttribute)
- **Errors:** (none)

## RegisterTransitGatewayMulticastGroupMembers

- **Input:** `TransitGatewayMulticastDomainId` (string, required), `GroupIpAddress` (string), `NetworkInterfaceIds` (list<string>, required), `DryRun` (boolean)
- **Output:** `RegisteredMulticastGroupMembers` (TransitGatewayMulticastRegisteredGroupMembers)
- **Errors:** (none)

## RegisterTransitGatewayMulticastGroupSources

- **Input:** `TransitGatewayMulticastDomainId` (string, required), `GroupIpAddress` (string), `NetworkInterfaceIds` (list<string>, required), `DryRun` (boolean)
- **Output:** `RegisteredMulticastGroupSources` (TransitGatewayMulticastRegisteredGroupSources)
- **Errors:** (none)

## RejectCapacityReservationBillingOwnership

- **Input:** `DryRun` (boolean), `CapacityReservationId` (string, required)
- **Output:** `Return` (boolean)
- **Errors:** (none)

## RejectTransitGatewayClientVpnAttachment

- **Input:** `TransitGatewayAttachmentId` (string, required), `DryRun` (boolean)
- **Output:** `TransitGatewayClientVpnAttachment` (TransitGatewayClientVpnAttachment)
- **Errors:** (none)

## RejectTransitGatewayMulticastDomainAssociations

- **Input:** `TransitGatewayMulticastDomainId` (string), `TransitGatewayAttachmentId` (string), `SubnetIds` (list<string>), `DryRun` (boolean)
- **Output:** `Associations` (TransitGatewayMulticastDomainAssociations)
- **Errors:** (none)

## RejectTransitGatewayPeeringAttachment

- **Input:** `TransitGatewayAttachmentId` (string, required), `DryRun` (boolean)
- **Output:** `TransitGatewayPeeringAttachment` (TransitGatewayPeeringAttachment)
- **Errors:** (none)

## RejectTransitGatewaySseConnectAttachment

- **Input:** `TransitGatewayAttachmentId` (string, required), `DryRun` (boolean)
- **Output:** `TransitGatewayAttachment` (TransitGatewayAttachment)
- **Errors:** (none)

## RejectTransitGatewayVpcAttachment

- **Input:** `TransitGatewayAttachmentId` (string, required), `DryRun` (boolean)
- **Output:** `TransitGatewayVpcAttachment` (TransitGatewayVpcAttachment)
- **Errors:** (none)

## RejectVpcEndpointConnections

- **Input:** `DryRun` (boolean), `ServiceId` (string, required), `VpcEndpointIds` (list<string>, required), `TransitGatewayAttachmentIds` (list<string>, len 0..50)
- **Output:** `Unsuccessful` (list<UnsuccessfulItem>)
- **Errors:** (none)

## RejectVpcPeeringConnection

- **Input:** `DryRun` (boolean), `VpcPeeringConnectionId` (string, required)
- **Output:** `Return` (boolean)
- **Errors:** (none)

## ReleaseAddress

- **Input:** `AllocationId` (string), `PublicIp` (string), `NetworkBorderGroup` (string), `DryRun` (boolean)
- **Output:** (no members)
- **Errors:** (none)

## ReleaseHosts

- **Input:** `HostIds` (list<string>, required)
- **Output:** `Successful` (list<string>), `Unsuccessful` (list<UnsuccessfulItem>)
- **Errors:** (none)

## ReleaseIpamPoolAllocation

- **Input:** `DryRun` (boolean), `IpamPoolId` (string, required), `Cidr` (string, required), `IpamPoolAllocationId` (string, required)
- **Output:** `Success` (boolean)
- **Errors:** (none)

## ReplaceIamInstanceProfileAssociation

- **Input:** `IamInstanceProfile` (IamInstanceProfileSpecification, required), `AssociationId` (string, required)
- **Output:** `IamInstanceProfileAssociation` (IamInstanceProfileAssociation)
- **Errors:** (none)

## ReplaceImageCriteriaInAllowedImagesSettings

- **Input:** `ImageCriteria` (list<ImageCriterionRequest>), `DryRun` (boolean)
- **Output:** `ReturnValue` (boolean)
- **Errors:** (none)

## ReplaceImageInstanceTypeSpecification

- **Input:** `ImageId` (string, required), `InstanceTypeSpecification` (InstanceTypeSpecificationRequest), `DryRun` (boolean)
- **Output:** `ReturnValue` (boolean)
- **Errors:** (none)

## ReplaceNetworkAclAssociation

- **Input:** `DryRun` (boolean), `AssociationId` (string, required), `NetworkAclId` (string, required)
- **Output:** `NewAssociationId` (string)
- **Errors:** (none)

## ReplaceNetworkAclEntry

- **Input:** `DryRun` (boolean), `NetworkAclId` (string, required), `RuleNumber` (integer, required), `Protocol` (string, required), `RuleAction` (RuleAction, one of: allow | deny, required), `Egress` (boolean, required), `CidrBlock` (string), `Ipv6CidrBlock` (string), `IcmpTypeCode` (IcmpTypeCode), `PortRange` (PortRange)
- **Output:** (no members)
- **Errors:** (none)

## ReplaceRoute

- **Input:** `DestinationPrefixListId` (string), `VpcEndpointId` (string), `LocalTarget` (boolean), `TransitGatewayId` (string), `LocalGatewayId` (string), `CarrierGatewayId` (string), `CoreNetworkArn` (string), `OdbNetworkArn` (string), `DryRun` (boolean), `RouteTableId` (string, required), `DestinationCidrBlock` (string), `GatewayId` (string), `DestinationIpv6CidrBlock` (string), `EgressOnlyInternetGatewayId` (string), `InstanceId` (string), `NetworkInterfaceId` (string), `VpcPeeringConnectionId` (string), `NatGatewayId` (string)
- **Output:** (no members)
- **Errors:** (none)

## ReplaceRouteTableAssociation

- **Input:** `DryRun` (boolean), `AssociationId` (string, required), `RouteTableId` (string, required)
- **Output:** `NewAssociationId` (string), `AssociationState` (RouteTableAssociationState)
- **Errors:** (none)

## ReplaceTransitGatewayRoute

- **Input:** `DestinationCidrBlock` (string, required), `TransitGatewayRouteTableId` (string, required), `TransitGatewayAttachmentId` (string), `Blackhole` (boolean), `DryRun` (boolean)
- **Output:** `Route` (TransitGatewayRoute)
- **Errors:** (none)

## ReplaceVpnTunnel

- **Input:** `VpnConnectionId` (string, required), `VpnTunnelOutsideIpAddress` (string, required), `ApplyPendingMaintenance` (boolean), `DryRun` (boolean)
- **Output:** `Return` (boolean)
- **Errors:** (none)

## ReportInstanceStatus

- **Input:** `DryRun` (boolean), `Instances` (list<string>, required), `Status` (ReportStatusType, one of: impaired | ok, required), `StartTime` (timestamp), `EndTime` (timestamp), `ReasonCodes` (list<ReportInstanceReasonCodes>, required), `Description` (string)
- **Output:** (no members)
- **Errors:** (none)

## RequestSpotFleet

- **Input:** `DryRun` (boolean), `SpotFleetRequestConfig` (SpotFleetRequestConfigData, required)
- **Output:** `SpotFleetRequestId` (string)
- **Errors:** (none)

## RequestSpotInstances

- **Input:** `LaunchSpecification` (RequestSpotLaunchSpecification), `TagSpecifications` (list<TagSpecification>), `InstanceInterruptionBehavior` (InstanceInterruptionBehavior, one of: hibernate | stop | terminate), `DryRun` (boolean), `SpotPrice` (string), `ClientToken` (string), `InstanceCount` (integer), `Type` (SpotInstanceType, one of: one-time | persistent), `ValidFrom` (timestamp), `ValidUntil` (timestamp), `LaunchGroup` (string), `AvailabilityZoneGroup` (string), `BlockDurationMinutes` (integer)
- **Output:** `SpotInstanceRequests` (list<SpotInstanceRequest>)
- **Errors:** (none)

## ResetAddressAttribute

- **Input:** `AllocationId` (string, required), `Attribute` (AddressAttributeName, one of: domain-name, required), `DryRun` (boolean)
- **Output:** `Address` (AddressAttribute)
- **Errors:** (none)

## ResetEbsDefaultKmsKeyId

- **Input:** `DryRun` (boolean)
- **Output:** `KmsKeyId` (string)
- **Errors:** (none)

## ResetFpgaImageAttribute

- **Input:** `DryRun` (boolean), `FpgaImageId` (string, required), `Attribute` (ResetFpgaImageAttributeName, one of: loadPermission)
- **Output:** `Return` (boolean)
- **Errors:** (none)

## ResetImageAttribute

- **Input:** `Attribute` (ResetImageAttributeName, one of: launchPermission, required), `ImageId` (string, required), `DryRun` (boolean)
- **Output:** (no members)
- **Errors:** (none)

## ResetInstanceAttribute

- **Input:** `DryRun` (boolean), `InstanceId` (string, required), `Attribute` (InstanceAttributeName, one of: blockDeviceMapping | disableApiStop | disableApiTermination | ebsOptimized | enaSupport | enclaveOptions | groupSet | instanceInitiatedShutdownBehavior | instanceType | kernel | productCodes | ramdisk | rootDeviceName | sourceDestCheck | …, required)
- **Output:** (no members)
- **Errors:** (none)

## ResetNetworkInterfaceAttribute

- **Input:** `DryRun` (boolean), `NetworkInterfaceId` (string, required), `SourceDestCheck` (string)
- **Output:** (no members)
- **Errors:** (none)

## ResetSnapshotAttribute

- **Input:** `Attribute` (SnapshotAttributeName, one of: createVolumePermission | productCodes, required), `SnapshotId` (string, required), `DryRun` (boolean)
- **Output:** (no members)
- **Errors:** (none)

## RestoreAddressToClassic

- **Input:** `DryRun` (boolean), `PublicIp` (string, required)
- **Output:** `PublicIp` (string), `Status` (Status, one of: InClassic | InVpc | MoveInProgress)
- **Errors:** (none)

## RestoreImageFromRecycleBin

- **Input:** `ImageId` (string, required), `DryRun` (boolean)
- **Output:** `Return` (boolean)
- **Errors:** (none)

## RestoreManagedPrefixListVersion

- **Input:** `DryRun` (boolean), `PrefixListId` (string, required), `PreviousVersion` (long, required), `CurrentVersion` (long, required)
- **Output:** `PrefixList` (ManagedPrefixList)
- **Errors:** (none)

## RestoreSnapshotFromRecycleBin

- **Input:** `SnapshotId` (string, required), `DryRun` (boolean)
- **Output:** `SnapshotId` (string), `OutpostArn` (string), `Description` (string), `Encrypted` (boolean), `OwnerId` (string), `Progress` (string), `StartTime` (timestamp), `State` (SnapshotState, one of: completed | error | pending | recoverable | recovering), `VolumeId` (string), `VolumeSize` (integer), `SseType` (SSEType, one of: none | sse-ebs | sse-kms)
- **Errors:** (none)

## RestoreSnapshotTier

- **Input:** `SnapshotId` (string, required), `TemporaryRestoreDays` (integer), `PermanentRestore` (boolean), `DryRun` (boolean)
- **Output:** `SnapshotId` (string), `RestoreStartTime` (timestamp), `RestoreDuration` (integer), `IsPermanentRestore` (boolean)
- **Errors:** (none)

## RestoreVolumeFromRecycleBin

- **Input:** `VolumeId` (string, required), `DryRun` (boolean)
- **Output:** `Return` (boolean)
- **Errors:** (none)

## RevokeClientVpnIngress

- **Input:** `ClientVpnEndpointId` (string, required), `TargetNetworkCidr` (string, required), `AccessGroupId` (string), `RevokeAllGroups` (boolean), `DryRun` (boolean)
- **Output:** `Status` (ClientVpnAuthorizationRuleStatus)
- **Errors:** (none)

## RevokeSecurityGroupEgress

- **Input:** `SecurityGroupRuleIds` (list<string>), `DryRun` (boolean), `GroupId` (string, required), `SourceSecurityGroupName` (string), `SourceSecurityGroupOwnerId` (string), `IpProtocol` (string), `FromPort` (integer), `ToPort` (integer), `CidrIp` (string), `IpPermissions` (list<IpPermission>)
- **Output:** `Return` (boolean), `UnknownIpPermissions` (list<IpPermission>), `RevokedSecurityGroupRules` (list<RevokedSecurityGroupRule>)
- **Errors:** (none)

## RevokeSecurityGroupIngress

- **Input:** `CidrIp` (string), `FromPort` (integer), `GroupId` (string), `GroupName` (string), `IpPermissions` (list<IpPermission>), `IpProtocol` (string), `SourceSecurityGroupName` (string), `SourceSecurityGroupOwnerId` (string), `ToPort` (integer), `SecurityGroupRuleIds` (list<string>), `DryRun` (boolean)
- **Output:** `Return` (boolean), `UnknownIpPermissions` (list<IpPermission>), `RevokedSecurityGroupRules` (list<RevokedSecurityGroupRule>)
- **Errors:** (none)

## RunInstances

- **Input:** `BlockDeviceMappings` (list<BlockDeviceMapping>), `ImageId` (string), `InstanceType` (InstanceType, one of: a1.2xlarge | a1.4xlarge | a1.large | a1.medium | a1.metal | a1.xlarge | c1.medium | c1.xlarge | c3.2xlarge | c3.4xlarge | c3.8xlarge | c3.large | c3.xlarge | c4.2xlarge | c4.4xlarge | c4.8xlarge | c4.large | c4.xlarge | c5.12xlarge | …), `Ipv6AddressCount` (integer), `Ipv6Addresses` (list<InstanceIpv6Address>), `KernelId` (string), `KeyName` (string), `MaxCount` (integer, required), `MinCount` (integer, required), `Monitoring` (RunInstancesMonitoringEnabled), `Placement` (Placement), `RamdiskId` (string), `SecurityGroupIds` (list<string>), `SecurityGroups` (list<string>), `SubnetId` (string), `UserData` (string), `ElasticGpuSpecification` (list<ElasticGpuSpecification>), `ElasticInferenceAccelerators` (list<ElasticInferenceAccelerator>), `TagSpecifications` (list<TagSpecification>), `LaunchTemplate` (LaunchTemplateSpecification), `InstanceMarketOptions` (InstanceMarketOptionsRequest), `CreditSpecification` (CreditSpecificationRequest), `CpuOptions` (CpuOptionsRequest), `CapacityReservationSpecification` (CapacityReservationSpecification), `HibernationOptions` (HibernationOptionsRequest), `LicenseSpecifications` (list<LicenseConfigurationRequest>), `MetadataOptions` (InstanceMetadataOptionsRequest), `EnclaveOptions` (EnclaveOptionsRequest), `PrivateDnsNameOptions` (PrivateDnsNameOptionsRequest), `MaintenanceOptions` (InstanceMaintenanceOptionsRequest), `DisableApiStop` (boolean), `EnablePrimaryIpv6` (boolean), `NetworkPerformanceOptions` (InstanceNetworkPerformanceOptionsRequest), `Operator` (OperatorRequest), `SecondaryInterfaces` (list<InstanceSecondaryInterfaceSpecificationRequest>), `DryRun` (boolean), `DisableApiTermination` (boolean), `InstanceInitiatedShutdownBehavior` (ShutdownBehavior, one of: stop | terminate), `PrivateIpAddress` (string), `ClientToken` (string, @idempotencyToken), `AdditionalInfo` (string), `NetworkInterfaces` (list<InstanceNetworkInterfaceSpecification>), `IamInstanceProfile` (IamInstanceProfileSpecification), `EbsOptimized` (boolean)
- **Output:** `ReservationId` (string), `OwnerId` (string), `RequesterId` (string), `Groups` (list<GroupIdentifier>), `Instances` (list<Instance>)
- **Errors:** (none)

## RunScheduledInstances

- **Input:** `ClientToken` (string, @idempotencyToken), `DryRun` (boolean), `InstanceCount` (integer), `LaunchSpecification` (ScheduledInstancesLaunchSpecification, required), `ScheduledInstanceId` (string, required)
- **Output:** `InstanceIdSet` (list<string>)
- **Errors:** (none)

## SearchLocalGatewayRoutes

- **Traits:** @paginated(inputToken=NextToken, outputToken=NextToken, items=Routes)
- **Input:** `LocalGatewayRouteTableId` (string, required), `Filters` (list<Filter>), `MaxResults` (integer), `NextToken` (string), `DryRun` (boolean)
- **Output:** `Routes` (list<LocalGatewayRoute>), `NextToken` (string)
- **Errors:** (none)

## SearchTransitGatewayMulticastGroups

- **Traits:** @paginated(inputToken=NextToken, outputToken=NextToken, items=MulticastGroups)
- **Input:** `TransitGatewayMulticastDomainId` (string, required), `Filters` (list<Filter>), `MaxResults` (integer, range 5..1000), `NextToken` (string), `DryRun` (boolean)
- **Output:** `MulticastGroups` (list<TransitGatewayMulticastGroup>), `NextToken` (string)
- **Errors:** (none)

## SearchTransitGatewayRoutes

- **Traits:** @paginated(inputToken=NextToken, outputToken=NextToken, items=Routes)
- **Input:** `TransitGatewayRouteTableId` (string, required), `Filters` (list<Filter>, required), `MaxResults` (integer, range 5..1000), `DryRun` (boolean), `NextToken` (string)
- **Output:** `Routes` (list<TransitGatewayRoute>), `AdditionalRoutesAvailable` (boolean), `NextToken` (string)
- **Errors:** (none)

## SendDiagnosticInterrupt

- **Input:** `InstanceId` (string, required), `DryRun` (boolean)
- **Output:** (no members)
- **Errors:** (none)

## StartDeclarativePoliciesReport

- **Input:** `DryRun` (boolean), `S3Bucket` (string, required), `S3Prefix` (string), `TargetId` (string, required), `TagSpecifications` (list<TagSpecification>)
- **Output:** `ReportId` (string)
- **Errors:** (none)

## StartInstances

- **Input:** `InstanceIds` (list<string>, required), `AdditionalInfo` (string), `DryRun` (boolean)
- **Output:** `StartingInstances` (list<InstanceStateChange>)
- **Errors:** (none)

## StartNetworkInsightsAccessScopeAnalysis

- **Input:** `NetworkInsightsAccessScopeId` (string, required), `DryRun` (boolean), `TagSpecifications` (list<TagSpecification>), `ClientToken` (string, @idempotencyToken, required)
- **Output:** `NetworkInsightsAccessScopeAnalysis` (NetworkInsightsAccessScopeAnalysis)
- **Errors:** (none)

## StartNetworkInsightsAnalysis

- **Input:** `NetworkInsightsPathId` (string, required), `AdditionalAccounts` (list<string>), `FilterInArns` (list<string>), `FilterOutArns` (list<string>), `DryRun` (boolean), `TagSpecifications` (list<TagSpecification>), `ClientToken` (string, @idempotencyToken, required)
- **Output:** `NetworkInsightsAnalysis` (NetworkInsightsAnalysis)
- **Errors:** (none)

## StartVpcEndpointServicePrivateDnsVerification

- **Input:** `DryRun` (boolean), `ServiceId` (string, required)
- **Output:** `ReturnValue` (boolean)
- **Errors:** (none)

## StopInstances

- **Input:** `InstanceIds` (list<string>, required), `Hibernate` (boolean), `SkipOsShutdown` (boolean), `DryRun` (boolean), `Force` (boolean)
- **Output:** `StoppingInstances` (list<InstanceStateChange>)
- **Errors:** (none)

## TerminateClientVpnConnections

- **Input:** `ClientVpnEndpointId` (string, required), `ConnectionId` (string), `Username` (string), `DryRun` (boolean)
- **Output:** `ClientVpnEndpointId` (string), `Username` (string), `ConnectionStatuses` (list<TerminateConnectionStatus>)
- **Errors:** (none)

## TerminateInstances

- **Input:** `InstanceIds` (list<string>, required), `Force` (boolean), `SkipOsShutdown` (boolean), `DryRun` (boolean)
- **Output:** `TerminatingInstances` (list<InstanceStateChange>)
- **Errors:** (none)

## UnassignIpv6Addresses

- **Input:** `Ipv6Prefixes` (list<string>), `NetworkInterfaceId` (string, required), `Ipv6Addresses` (list<string>)
- **Output:** `NetworkInterfaceId` (string), `UnassignedIpv6Addresses` (list<string>), `UnassignedIpv6Prefixes` (list<string>)
- **Errors:** (none)

## UnassignPrivateIpAddresses

- **Input:** `Ipv4Prefixes` (list<string>), `NetworkInterfaceId` (string, required), `PrivateIpAddresses` (list<string>)
- **Output:** (no members)
- **Errors:** (none)

## UnassignPrivateNatGatewayAddress

- **Input:** `NatGatewayId` (string, required), `PrivateIpAddresses` (list<string>, required), `MaxDrainDurationSeconds` (integer, range 1..4000), `DryRun` (boolean)
- **Output:** `NatGatewayId` (string), `NatGatewayAddresses` (list<NatGatewayAddress>)
- **Errors:** (none)

## UnlockSnapshot

- **Input:** `SnapshotId` (string, required), `DryRun` (boolean)
- **Output:** `SnapshotId` (string)
- **Errors:** (none)

## UnmonitorInstances

- **Input:** `InstanceIds` (list<string>, required), `MetricCategoryIds` (list<string>), `DryRun` (boolean)
- **Output:** `InstanceMonitorings` (list<InstanceMonitoring>)
- **Errors:** (none)

## UpdateCapacityManagerMonitoredTagKeys

- **Input:** `ActivateTagKeys` (list<string>), `DeactivateTagKeys` (list<string>), `DryRun` (boolean), `ClientToken` (string, @idempotencyToken)
- **Output:** `CapacityManagerTagKeys` (list<CapacityManagerMonitoredTagKey>)
- **Errors:** (none)

## UpdateCapacityManagerOrganizationsAccess

- **Input:** `OrganizationsAccess` (boolean, required), `DryRun` (boolean), `ClientToken` (string, @idempotencyToken)
- **Output:** `CapacityManagerStatus` (CapacityManagerStatus, one of: disabled | enabled), `OrganizationsAccess` (boolean)
- **Errors:** (none)

## UpdateInterruptibleCapacityReservationAllocation

- **Input:** `CapacityReservationId` (string, required), `TargetInstanceCount` (integer), `DryRun` (boolean), `ZeroSizePreference` (ZeroSizePreference, one of: default | retain)
- **Output:** `InterruptibleCapacityReservationId` (string), `SourceCapacityReservationId` (string), `InstanceCount` (integer), `TargetInstanceCount` (integer), `Status` (InterruptibleCapacityReservationAllocationStatus, one of: active | canceled | canceling | failed | pending | updating), `InterruptionType` (InterruptionType, one of: adhoc)
- **Errors:** (none)

## UpdateSecurityGroupRuleDescriptionsEgress

- **Input:** `DryRun` (boolean), `GroupId` (string), `GroupName` (string), `IpPermissions` (list<IpPermission>), `SecurityGroupRuleDescriptions` (list<SecurityGroupRuleDescription>)
- **Output:** `Return` (boolean)
- **Errors:** (none)

## UpdateSecurityGroupRuleDescriptionsIngress

- **Input:** `DryRun` (boolean), `GroupId` (string), `GroupName` (string), `IpPermissions` (list<IpPermission>), `SecurityGroupRuleDescriptions` (list<SecurityGroupRuleDescription>)
- **Output:** `Return` (boolean)
- **Errors:** (none)

## ValidateSecurityGroupQuotasForInterface

- **Input:** `SecurityGroupIds` (list<string>, required), `DryRun` (boolean)
- **Output:** `Valid` (boolean)
- **Errors:** (none)

## WithdrawByoipCidr

- **Input:** `Cidr` (string, required), `DryRun` (boolean)
- **Output:** `ByoipCidr` (ByoipCidr)
- **Errors:** (none)
