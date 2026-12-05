Issue-Source: trace-sweep-divergence
Issue-Trace: ssm-catalog-list-documents
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ssm-catalog-list-documents
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm|ListDocuments|2xx->2xx|$.DocumentIdentifiers[Name="AWSQuickSetupType-ConfigureDevOpsGuru"].PlatformTypes[*]
Issue-Key: ssm|ListDocuments|2xx->2xx|$.DocumentIdentifiers[Name="AWSQuickSetupType-DeployConformancePack"].PlatformTypes[*]
Issue-Key: ssm|ListDocuments|2xx->2xx|$.DocumentIdentifiers[Name="AWSQuickSetupType-EnableAREX"].PlatformTypes[*]
Issue-Key: ssm|ListDocuments|2xx->2xx|$.DocumentIdentifiers[Name="AWSQuickSetupType-EnableConfigRecording"].PlatformTypes[*]
Issue-Key: ssm|ListDocuments|2xx->2xx|$.DocumentIdentifiers[Name="AWSQuickSetupType-EnableDHMC"].PlatformTypes[*]
Issue-Key: ssm|ListDocuments|2xx->2xx|$.DocumentIdentifiers[Name="AWSQuickSetupType-ManageInstanceProfile"].PlatformTypes[*]
Issue-Key: ssm|ListDocuments|2xx->2xx|$.DocumentIdentifiers[Name="AWSQuickSetupType-PropagateJustInTimeNodeAccessPolicies"].PlatformTypes[*]
Issue-Key: ssm|ListDocuments|2xx->2xx|$.DocumentIdentifiers[Name="AWSQuickSetupType-SSM-ManageResources"].PlatformTypes[*]
Issue-Key: ssm|ListDocuments|2xx->2xx|$.DocumentIdentifiers[Name="AWSQuickSetupType-Scheduler-ApplyInstanceState"].PlatformTypes[*]
Issue-Key: ssm|ListDocuments|2xx->2xx|$.DocumentIdentifiers[Name="AWSQuickSetupType-Scheduler-ChangeCalendarState"].PlatformTypes[*]
Issue-Key: ssm|ListDocuments|2xx->2xx|$.DocumentIdentifiers[Name="AWSQuickSetupType-SetupJITNAResources"].PlatformTypes[*]
Issue-Related: 20261114T164648Z-ssm-2-net-new-causes-sendautomationsignal-stopstep-precondition.md
Issue-Related: 20261125T060148Z-ssm-seeded-patch-and-document-reference-catalogs-are.md
Issue-Related: 20261202T163758Z-ssm-seeded-reference-catalogs-diverge-from-aws-across.md
Issue-Commit: d3f379104ca17c54ed37bc435ed058cff9c1a31d

# ListDocuments serves seeded AWS public document metadata that diverges from AWS

> _Note: this issue was identified against the code base at commit `d3f379104ca17c54ed37bc435ed058cff9c1a31d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListDocuments

## Description
Cause 1 of 1: the seeded catalog of AWS-owned (public) SSM documents that ListDocuments pages out carries per-document metadata that does not match what AWS returns for those same AWS-* document names. The response status and envelope are right (200, DocumentIdentifiers list with the expected document Names); the divergence is in the per-document member values, and it affects a large fraction of the catalog at once, which is why it is one root cause rather than one defect per document.

AWS: ListDocuments (Smithy: ListDocuments -> ListDocumentsResult.DocumentIdentifiers : DocumentIdentifierList of com.amazonaws.ssm#DocumentIdentifier) returns, per document, DocumentIdentifier members Name, CreatedDate (target DateTime, doc "The date the SSM document was created"), Owner, PlatformTypes (PlatformTypeList, "The operating system platform"), DocumentVersion, DocumentType (enum), SchemaVersion (DocumentSchemaVersion, pattern ^([0-9]+)\\.([0-9]+)$), DocumentFormat (enum, doc "The document format, either JSON or YAML"), TargetType (pattern ^\\/[\\w\\.\\-\\:\\/]*$, e.g. /AWS::EC2::Instance), ReviewStatus, Author, DisplayName, Requires and Tags. For an AWS-owned document these values are properties of the published document itself: each AWS-* document has its own real publication date, its own authored format (JSON or YAML), its own schema version, its own supported platform list and, where the document acts on a resource, its own TargetType. The response also carries a per-document Categories list for AWS-owned documents; the on-disk model does not declare a Categories member, so for that member this is recorded behavior only - the recording shows AWS returning e.g. Categories ['PatchManagement'] for AWS-ApplyPatchBaseline and ['InstanceManagement'] for AWS-ArchiveEBSVolumeSnapshots, and returning no Categories for documents that have none.

Emulator: the emulator answers 200 with the same document names but substitutes catalog-wide placeholder/default metadata instead of each document's real published values:
- CreatedDate is a single constant for essentially every seeded document (the replay shows 1451606400, i.e. 1970-01-01-epoch-based 2016-01-01T00:00:00Z) rather than that document's own publication date, and for at least one document it is instead a value derived from emulator boot/seed time (AWS-ApplyAnsiblePlaybooks got 1758834443.39 where the recording has 1568312907.315).
- DocumentFormat is reported 'JSON' for documents AWS publishes as 'YAML' (AWS-AddOpsItemDedupStringToEventBridgeRule, AWS-ArchiveEBSVolumeSnapshots, AWS-AttachExcludeConditionToS3DenyPolicies, AWS-BulkEditOpsItems, ... many Automation runbooks).
- Categories is absent where AWS returns one (AWS-ApplyPatchBaseline, AWS-ArchiveEBSVolumeSnapshots, AWS-AttachEBSVolume, AWS-ConfigureAWSPackage, ...), and is wrong-sized where present (AWS-StartEC2Instance / AWS-TerminateEC2Instance Categories[1]).
- TargetType is absent where AWS returns one (AWS-ArchiveEBSVolumeSnapshots -> /AWS::EC2::Volume, AWS-AttachEBSVolume, AWS-CopySnapshot, ...).
- PlatformTypes carries extra entries from a default all-platforms list: AWS-ApplyPatchBaseline is reported with 'Linux' and 'MacOS' appended although AWS lists only the platform(s) the document supports; the same extra-platform padding appears on AWS-ConfigureWindowsUpdate, AWS-InstallMissingWindowsUpdates, AWS-InstallSpecificWindowsUpdates, AWS-ConfigureDocker, AWS-RunDockerAction and others, and conversely AWS-ConfigureKernelLivePatching / AWS-RunAnsiblePlaybook / AWS-RunSaltState get a different platform list than AWS's.
- SchemaVersion is reported as a constant '2.2' for documents AWS publishes at another schema version ('1.2' for AWS-ApplyPatchBaseline, and mismatches on AWS-ConfigureWindowsUpdate, AWS-InstallAmazonECSAgent, AWS-InstallMissingWindowsUpdates, AWS-InstallSpecificWindowsUpdates, AWS-ListWindowsInventory, AWS-PasswordReset, AWS-RefreshAssociation, AWS-RunAnsiblePlaybook, AWS-RunDockerAction, AWS-RunSaltState, AWS-JoinDirectoryServiceDomain-V2).
- DocumentType is wrong for some documents (AWS-InstallAmazonECSAgent, AWS-PasswordReset), and Author / Description / ReviewStatus / DocumentFormat all diverge for AWS-HelloWorldChangeTemplate.

Why: a client that uses ListDocuments to choose a document gets the wrong answer. Code that filters or branches on DocumentFormat cannot tell a YAML runbook from a JSON one; code that branches on SchemaVersion (1.2 Command documents are parameterised differently from 2.2 ones) picks the wrong execution path; code that filters by PlatformTypes will offer a Windows-only patching document for a Linux or macOS node because the emulator pads the platform list; code that filters by TargetType or Categories (the SSM console's document browser and Automation's runbook pickers both do) sees those documents as uncategorised and untargeted and drops them from the result. The constant CreatedDate also makes any ordering or "newest document" logic degenerate, and the one document whose CreatedDate tracks emulator seed time makes the catalog non-deterministic across boots.

Fix: the seeded AWS-owned document catalog and the projection that builds DocumentIdentifier for ListDocuments, in the ssm service crate (service-com-amazonaws-ssm-amazonssm). Each seeded AWS-* document needs its own recorded CreatedDate, DocumentFormat, SchemaVersion, DocumentType, PlatformTypes, TargetType, Categories, Author, Description and ReviewStatus carried in the seed data, and the ListDocuments projection must emit the stored value rather than a crate-wide default (constant date, 'JSON', '2.2', all-platforms list) and must omit TargetType/Categories only where the document genuinely has none.

Traces: ssm-catalog-list-documents#task#1 (ListDocuments, 200 -> 200, cluster key service=ssm|ListDocuments|status=200->200 over ~450 DocumentIdentifiers[...] member paths).

Related open issues that do NOT cover this: '20261202T163758Z-ssm-seeded-reference-catalogs-diverge-from-aws-across.md' and '20261125T060148Z-ssm-seeded-patch-and-document-reference-catalogs-are.md' own the DescribeAvailablePatches and GetInventorySchema clusters of the same corpus; the 20261202 issue even names the fixture 'ssm-catalog-list-documents' in its Issue-Trace-Ids, but it names it WITHOUT a step, so the replay report does not report this ListDocuments cluster as owned by it and a fixer closing those issues would not re-replay this step. '20261202T163758Z-ssm-document-automation-session-and-execution-preview-reads.md' covers GetDocument/GetAutomationExecution reads, not the ListDocuments catalog projection.

## Evidence
Replay of fixture ssm-catalog-list-documents, step task#1 (ListDocuments): expected 200, got 200, verdict mismatch, divergence_key service=ssm|ListDocuments|status=200->200.

Representative member-level diffs reported by the replay (expected = recorded AWS, got = emulator):
- $.DocumentIdentifiers[Name="AWS-ASGEnterStandby"].CreatedDate: expected 1518661792.37, got 1451606400
- $.DocumentIdentifiers[Name="AWS-ASGExitStandby"].CreatedDate: expected 1518661798.115, got 1451606400
- $.DocumentIdentifiers[Name="AWS-ApplyAnsiblePlaybooks"].CreatedDate: expected 1568312907.315, got 1758834443.39 (emulator seed-time value)
- $.DocumentIdentifiers[Name="AWS-AddOpsItemDedupStringToEventBridgeRule"].DocumentFormat: expected 'YAML', got 'JSON'
- $.DocumentIdentifiers[Name="AWS-ApplyPatchBaseline"].Categories: expected ['PatchManagement'], got None
- $.DocumentIdentifiers[Name="AWS-ApplyPatchBaseline"].SchemaVersion: expected '1.2', got '2.2'
- $.DocumentIdentifiers[Name="AWS-ApplyPatchBaseline"].PlatformTypes[1]: extra (expected None, got 'Linux')
- $.DocumentIdentifiers[Name="AWS-ApplyPatchBaseline"].PlatformTypes[2]: extra (expected None, got 'MacOS')
- $.DocumentIdentifiers[Name="AWS-ArchiveEBSVolumeSnapshots"].Categories: expected ['InstanceManagement'], got None
- $.DocumentIdentifiers[Name="AWS-ArchiveEBSVolumeSnapshots"].TargetType: expected '/AWS::EC2::Volume', got None
- $.DocumentIdentifiers[Name="AWS-ArchiveEBSVolumeSnapshots"].DocumentFormat: expected 'YAML', got 'JSON'
- further keys in the same cluster: AWS-HelloWorldChangeTemplate.Author/.Description/.ReviewStatus, AWS-InstallAmazonECSAgent.DocumentType/.SchemaVersion, AWS-PasswordReset.DocumentType/.SchemaVersion, AWS-ConfigureS3BucketPublicAccessBlock (whole entry), plus .CreatedDate on essentially every AWS-* document in the page.

The specific dates, document names and category strings above are the recorded examples; the requirement is that each seeded AWS-owned document report ITS OWN published CreatedDate, DocumentFormat, SchemaVersion, DocumentType, PlatformTypes, TargetType and Categories, not a catalog-wide default or a seed-time clock value.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1.
2. Replay fixture ssm-catalog-list-documents, step task#1: a ListDocuments call over the AWS-owned (public) document catalog.
3. Compare the returned DocumentIdentifiers entries member-by-member against the recorded response: the names match but CreatedDate is the same constant for nearly every document, DocumentFormat is 'JSON' for documents recorded as 'YAML', SchemaVersion is '2.2' where the recording has another version, PlatformTypes carries extra platforms, and Categories/TargetType are missing where the recording has them.
4. Equivalent by hand: `aws ssm list-documents --filters Key=Owner,Values=Amazon` and inspect DocumentFormat/SchemaVersion/PlatformTypes/TargetType/Categories/CreatedDate for AWS-ApplyPatchBaseline and AWS-ArchiveEBSVolumeSnapshots.
