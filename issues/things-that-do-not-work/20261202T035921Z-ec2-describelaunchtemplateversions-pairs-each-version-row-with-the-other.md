Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override
Issue-Step: task#15
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|DescribeLaunchTemplateVersions|2xx->2xx|$.DescribeLaunchTemplateVersionsResponse.launchTemplateVersionSet.item[*].defaultVersion
Issue-Key: ec2|DescribeLaunchTemplateVersions|2xx->2xx|$.DescribeLaunchTemplateVersionsResponse.launchTemplateVersionSet.item[*].launchTemplateData.networkInterfaceSet.item.associatePublicIpAddress
Issue-Key: ec2|DescribeLaunchTemplateVersions|2xx->2xx|$.DescribeLaunchTemplateVersionsResponse.launchTemplateVersionSet.item[*].launchTemplateData.networkInterfaceSet.item.groupSet
Issue-Key: ec2|DescribeLaunchTemplateVersions|2xx->2xx|$.DescribeLaunchTemplateVersionsResponse.launchTemplateVersionSet.item[*].versionNumber
Issue-Commit: 97617084dc08820c199a20ca08f1c2c17ed2605b

# DescribeLaunchTemplateVersions pairs each version row with the other version's number, default flag and launchTemplateData

> _Note: this issue was identified against the code base at commit `97617084dc08820c199a20ca08f1c2c17ed2605b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeLaunchTemplateVersions

## Description
1 cause.

Cause 1 of 1: version rows are returned with swapped identity (fixture ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override, step task#15).
AWS: Smithy LaunchTemplateVersion carries VersionNumber (xmlName versionNumber, long), DefaultVersion (xmlName defaultVersion, boolean, 'Indicates whether the version is the default version') and LaunchTemplateData (xmlName launchTemplateData, ResponseLaunchTemplateData). DescribeLaunchTemplateVersions returns one row per version in ascending version order, each row carrying its OWN version number, its own default flag (true only for the template's current default version — here version 1, which was kept as default when version 2 was created without --set-default-version) and its own launchTemplateData (version 1 was created with a network interface that names a security group; version 2 with associatePublicIpAddress true).
Emulator: answers 200 but the first row reports versionNumber 2 / defaultVersion false and the second versionNumber 1 / defaultVersion true, and each row's launchTemplateData belongs to the other version: the first row's networkInterfaceSet.item.groupSet is absent (the sg-bearing data that belongs to version 1) and the second row's networkInterfaceSet.item.associatePublicIpAddress is absent (the flag that belongs to version 2).
Why: a client that reads the template's versions to decide which one to launch from — or that resolves $Default — launches the wrong version's configuration: it gets a network interface with no security group, or a public-IP association it did not ask for, and 'defaultVersion' points at the version it did not set as default.
Fix: the DescribeLaunchTemplateVersions handler's version projection and the launch-template state that records per-version data and the current default version (the row/version pairing and the ordering of the launchTemplateVersionSet).

Traces: ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override#task#15.

## Evidence
ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override#task#15, status 200 vs 200:
$.DescribeLaunchTemplateVersionsResponse.launchTemplateVersionSet.item[0].versionNumber: expected '1', got '2'
$...item[0].defaultVersion: expected 'true', got 'false'
$...item[0].launchTemplateData.networkInterfaceSet.item.groupSet: missing (expected {'groupId': 'sg-...'}, got None)
$...item[1].versionNumber: expected '2', got '1'
$...item[1].defaultVersion: expected 'false', got 'true'
$...item[1].launchTemplateData.networkInterfaceSet.item.associatePublicIpAddress: missing (expected 'true', got None)

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture ec2-asgssh-traj-template-public-ip-flag-shape-and-version-override up to step task#15: a launch template is created (version 1, network interface with a security group), a second version is added (associatePublicIpAddress true) without changing the default, then DescribeLaunchTemplateVersions is called.
3. Compare each launchTemplateVersionSet item's versionNumber, defaultVersion and launchTemplateData with the recorded response.
