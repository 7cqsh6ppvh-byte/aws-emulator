Issue-Source: trace-sweep-divergence
Issue-Trace: launch-wizard-catalog-list-workload-deployment-patterns
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: launch-wizard-catalog-list-workload-deployment-patterns launch-wizard-catalog-list-workloads
Issue-Shape-Id: com.amazonaws.launchwizard#LaunchWizard
Issue-Key: launch-wizard|ListWorkloadDeploymentPatterns|2xx->2xx|$.workloadDeploymentPatterns[*]
Issue-Key: launch-wizard|ListWorkloadDeploymentPatterns|2xx->4xx|$.workloadDeploymentPatterns
Issue-Key: launch-wizard|ListWorkloadDeploymentPatterns|2xx->4xx|status
Issue-Key: launch-wizard|ListWorkloads|2xx->2xx|$.workloads[*]
Issue-Key: launch-wizard|ListWorkloads|2xx->2xx|$.workloads[*].documentationUrl
Issue-Commit: a0d4f0f1d4599d430228adb06248a45e4285f3a4

# launch-wizard catalog list responses serve emulator-authored workload and pattern prose and omit the RDGW workload

> _Note: this issue was identified against the code base at commit `a0d4f0f1d4599d430228adb06248a45e4285f3a4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListWorkloadDeploymentPatterns

## Description
The Launch Wizard workload catalog the emulator serves is a locally invented catalog rather than the catalog AWS publishes: the per-pattern and per-workload `displayName`, `description` and `documentationUrl` strings are emulator-authored paraphrases (several follow a visible local template, e.g. "<displayName> deployment for <workload>." / "Version <v> of this deployment pattern. ..."), the SAP pattern set contains entries AWS does not list and is ordered differently, and one whole workload (RDGW) is absent from the catalog so its pattern list answers 404. Launch Wizard's catalog is a read-only, service-owned reference catalog: these strings and this membership ARE the response, so a wrong catalog is a wrong API. SIX distinct causes, all on the catalog store behind listWorkloadDeploymentPatterns/listWorkloads.

Cause 1 of 6 — ListWorkloadDeploymentPatterns(workloadName=MicrosoftActiveDirectory) serves wrong pattern prose.
AWS: Smithy: ListWorkloadDeploymentPatterns -> WorkloadDeploymentPatternDataSummaryList of WorkloadDeploymentPatternDataSummary {workloadName, deploymentPatternName, workloadVersionName, deploymentPatternVersionName, displayName, description, status, accountConstraints}; http POST /listWorkloadDeploymentPatterns, success 200. The model constrains the member shapes but not the catalog text, so the catalog prose is recorded behavior only: the recording shows AWS returning, for each Active Directory pattern, the published AWS catalog text — e.g. deploymentPatternName `adAwsManagedNewVpc` with displayName "AWS Managed Microsoft AD - new VPC" and description "Builds a new AWS environment (VPC and other components), deploys  AD DS with AWS Directory Service into this new VPC." (note the double space, as AWS serves it), and deploymentPatternName `adOnPremiseExistingVpc` with displayName "Extend on-premises AD - existing VPC" and description "Deploys two Windows EC2 instances into existing AWS infrastructure."
Emulator: 200, but every Active Directory entry past the first carries emulator-authored text: `adAwsManagedNewVpc` description "Deploys AD DS with AWS Directory Service into new AWS infrastructure."; `adOnPremiseExistingVpc` displayName "On-premise AD - existing VPC" and description "Extends an on-premises AD DS into existing AWS infrastructure."; `adOnPremiseNewVpc` likewise. The `deploymentPatternName`/version/status/accountConstraints members match; only the human-readable catalog fields diverge, so the replay reports $.workloadDeploymentPatterns[1]..[5] as missing-and-replaced.
Why: a client that renders the Launch Wizard pattern picker, or that matches a pattern by its displayName or asserts on the catalog description it read from AWS, shows or selects the wrong thing against the emulator; snapshot tests of the catalog never match.
Fix: the launchwizard crate's seeded workload-catalog data (the pattern-catalog constants read by the ListWorkloadDeploymentPatterns handler) must carry AWS's published displayName/description for every Active Directory pattern verbatim, including AWS's own whitespace.
Traces: launch-wizard-catalog-list-workload-deployment-patterns#task#2.

Cause 2 of 6 — ListWorkloadDeploymentPatterns(workloadName=SAP) serves a different pattern SET and ordering.
AWS: recorded behavior only (Smithy models the member shapes, not catalog membership): the recording shows the SAP workload's patterns at workloadVersionName 1.0.27 including `SapNWOnAseMulti` (displayName "SAP Netweaver on SAP ASE database multiple instances deployment", description "Deploy an SAP NetWeaver system in a distributed deployment model, which includes an ASCS/PAS server, single/multiple SAP ASE servers running SAP ASE databases, and multiple application servers."), `SapNWOnAseSingle` (description "Deploy an SAP application on the same Amazon EC2 instance as your SAP ASE Database.") and `SapNWOnHanaHA`, in AWS's order.
Emulator: 200, but at the index where AWS lists `SapNWOnAseMulti` it lists `SapNWOnAseHA` — a pattern not in the recorded AWS set — and the entries it does share carry local descriptions (`SapNWOnAseSingle`: "Deploy SAP NetWeaver on an SAP ASE database in a single-node, scale-up architecture."). $.workloadDeploymentPatterns[3]..[7] diverge.
Why: a client enumerating SAP deployment patterns is offered a pattern that does not exist in AWS and is not offered one that does; a subsequent CreateDeployment against the emulator-only pattern would succeed where AWS refuses it, and against the real pattern would 404.
Fix: same component — the seeded SAP pattern catalog must contain exactly AWS's pattern set for each workload version, in AWS's order, with AWS's text.
Traces: launch-wizard-catalog-list-workload-deployment-patterns#task#3.

Cause 3 of 6 — ListWorkloadDeploymentPatterns(workloadName=SO0062) descriptions are generated from the displayName.
AWS: recorded behavior only: `ALB-ECS` description "Deploys the load testing infrastructure behind an Application Load Balancer with ECS-hosted web console, suitable for environments requiring private network access without CloudFront."; `Default` description "Deploys a fully serverless load testing infrastructure using Fargate containers for JMeter, K6, and Locust test frameworks and executes tests across AWS regions to simulate millions of users."; `Headless` likewise descriptive.
Emulator: 200 with descriptions synthesised from the displayName — "ALB deployed web console (ECS) deployment for Distributed Load Testing on AWS." and "CloudFront deployed web console deployment for Distributed Load Testing on AWS." The template ("<pattern label> deployment for <workload label>.") is the emulator's, not AWS's. $.workloadDeploymentPatterns[0]..[2] diverge.
Why: the description is the only prose telling a caller what a pattern deploys; a generated restatement of the title conveys none of AWS's content, so any client surfacing or asserting on it diverges.
Fix: same component — store AWS's per-pattern description text instead of deriving description from displayName.
Traces: launch-wizard-catalog-list-workload-deployment-patterns#task#4.

Cause 4 of 6 — ListWorkloadDeploymentPatterns(workloadName=SQL) serves wrong displayName and description.
AWS: recorded behavior only: `SQLHAAlwaysOn` displayName "SQL Server - Always On (AG) - Windows", description "Builds a new AWS environment including VPC and other infrastructure components (optional), and then deploys SQL Server Always On Availability Groups (AG) across multiple Availability Zones on Windows instances."; `SQLHAFCIONTAP` displayName "SQL Server - FCI - FSx ONTAP", description "Builds a new AWS environment including VPC and other infrastructure components (optional), and then deploys SQL Server using Windows Server Failover Clustering (WSFC) with FSx ONTAP storage options."
Emulator: 200 with `SQLHAAlwaysOn` description "Deploy Microsoft SQL Server on Windows with an Always On availability group across two Availability Zones." and `SQLHAFCIONTAP` displayName "SQL Server - FCI with Amazon FSx for NetApp ONTAP - Windows" / description "Deploy Microsoft SQL Server on Windows as a failover cluster instance on shared Amazon FSx for NetApp ONTAP storage." — i.e. both the label and the prose are locally authored. $.workloadDeploymentPatterns[0]..[7] diverge.
Why: the SQL pattern labels are what a client matches on and displays; a different label breaks pattern selection by displayName and any recorded-catalog comparison.
Fix: same component — seed AWS's SQL pattern displayName/description text verbatim.
Traces: launch-wizard-catalog-list-workload-deployment-patterns#task#5.

Cause 5 of 6 — ListWorkloadDeploymentPatterns(workloadName=RDGW) answers 404 instead of listing the RDGW patterns.
AWS: Smithy: ListWorkloadDeploymentPatterns errors ResourceNotFoundException (httpError 404, doc "The specified workload or deployment resource can't be found."), ValidationException (400), InternalServerException (500); success 200. `RDGW` matches the modelled WorkloadName pattern ^[A-Za-z][a-zA-Z0-9-_]*$ and is a real workload, so AWS answers 200 with its two patterns: `RDGWExistingVpc` (displayName "Existing VPC") and `RDGWNewVpc` (displayName "New VPC", description "Builds a new AWS environment (VPC and other components), and deploys Remote Desktop Gateway."), both status ACTIVE at version 1.1.0. ResourceNotFoundException is reserved for a workload that does not exist.
Emulator: HTTP 404 with no workloadDeploymentPatterns at all ($.workloadDeploymentPatterns missing; status expected 200, got 404), because the RDGW workload is absent from the seeded catalog. The refusal identity is therefore wrong for a workload AWS serves — a client cannot distinguish "this workload is not a Launch Wizard workload" from "this emulator was not seeded with it".
Why: Remote Desktop Gateway becomes undeployable through the emulator: the pattern list is empty, so pattern selection and every downstream CreateDeployment for RDGW fail at the catalog lookup rather than proceeding.
Fix: the seeded catalog must include the RDGW workload and its ACTIVE patterns at version 1.1.0; the handler's not-found path should then only be reached for a genuinely unknown workloadName. The 404 ResourceNotFoundException message, when it IS correct, is fixed AWS text with the requested workload name as its only variable part — never a locally worded string.
Traces: launch-wizard-catalog-list-workload-deployment-patterns#task#6 (cluster also covers #task#7).

Cause 6 of 6 — ListWorkloads serves wrong workload descriptions and documentation URLs.
AWS: Smithy: ListWorkloads -> WorkloadDataSummaryList, POST /listWorkloads, success 200; WorkloadDataSummary models workloadName/displayName/status/accountConstraints, and the description/documentationUrl/workloadOwnerDisplayName members the recording carries are recorded behavior only. The recording shows `SO0023` description "Dynamic Image Transformation for Amazon CloudFront is a solution to provide dynamic image handling to help you maintain high-quality images on your websites."; `SAP` description "AWS Launch Wizard for SAP is a service that guides you through the sizing, configuration, and deployment of SAP applications on AWS." with documentationUrl ".../launchwizard/latest/userguide/launch-wizard-sap.html" and NO workloadOwnerDisplayName; `SO0062` likewise with AWS's own description and documentation URL.
Emulator: 200 with locally authored prose for every workload past the first — SO0023 "Deploy the Dynamic Image Transformation for Amazon CloudFront solution, which serves images stored in Amazon S3 through Amazon CloudFront, transformed as each request asks for them."; SAP "AWS Launch Wizard for SAP guides you through sizing, configuration, and deployment of SAP applications on EC2." — plus a documentationUrl pointing at the non-existent "launch-wizard-sap-landing.html" page instead of AWS's "launch-wizard-sap.html", and an extra workloadOwnerDisplayName "AWS Launch Wizard" on an entry that carries none. $.workloads[1]..[6] and $.workloads[2].documentationUrl / $.workloads[3].documentationUrl diverge.
Why: the workload catalog is the entry point of every Launch Wizard flow; a client that renders it shows wrong descriptions, and the documentationUrl it hands a user is a 404 on docs.aws.amazon.com. The document-page slug is part of AWS's published response, not a per-environment value.
Fix: same component — the workload-catalog seed behind the ListWorkloads handler must carry AWS's description, documentationUrl and workloadOwnerDisplayName (present only where AWS sends it) per workload, rather than generated prose and a derived doc slug.
Traces: launch-wizard-catalog-list-workloads#task#1.

Note: the related open issue 20261125T031912Z-launchwizard-listdeploymentpatternversions-ignores-the-request-s-page-scope.md owns the ListDeploymentPatternVersions pagination divergence on this service and does NOT cover any of the six causes above. The earlier catalog issue 20261029T234833Z-launchwizard-seeded-workload-catalog-is-missing-real-aws-deployment... is resolved and likewise does not cover them.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, /__admin/health 200, 24/33 steps passed, score 72.7%).

Cause 1 — fixture launch-wizard-catalog-list-workload-deployment-patterns step task#2, ListWorkloadDeploymentPatterns, expected 200 / actual 200:
  $.workloadDeploymentPatterns[1] expected {... 'deploymentPatternName': 'adAwsManagedNewVpc', 'description': 'Builds a new AWS environment (VPC and other components), deploys  AD DS with AWS Directory Service into this new VPC.', 'displayName': 'AWS Managed Microsoft AD - new VPC' ...}, got {... 'description': 'Deploys AD DS with AWS Directory Service into new AWS infrastructure.' ...}
  $.workloadDeploymentPatterns[2] expected displayName 'Extend on-premises AD - existing VPC' / description 'Deploys two Windows EC2 instances into existing AWS infrastructure.', got displayName 'On-premise AD - existing VPC' / description 'Extends an on-premises AD DS into existing AWS infrastructure.'
  $.workloadDeploymentPatterns[3]..[5] diverge the same way (adOnPremiseNewVpc expected description 'Builds a new AWS environment (VPC and other components), deploys two Windows EC2 instances into this new VPC.').

Cause 2 — same fixture step task#3, expected 200 / actual 200:
  $.workloadDeploymentPatterns[3] expected deploymentPatternName 'SapNWOnAseMulti' (displayName 'SAP Netweaver on SAP ASE database multiple instances deployment'), got 'SapNWOnAseHA' (displayName 'SAP NetWeaver on SAP ASE database cross AZ high availability deployment').
  $.workloadDeploymentPatterns[4] 'SapNWOnAseSingle' expected description 'Deploy an SAP application on the same Amazon EC2 instance as your SAP ASE Database.', got 'Deploy SAP NetWeaver on an SAP ASE database in a single-node, scale-up architecture.'
  $.workloadDeploymentPatterns[5]..[7] diverge likewise (expected 'SapNWOnHanaHA').

Cause 3 — same fixture step task#4, expected 200 / actual 200:
  $.workloadDeploymentPatterns[0] 'ALB-ECS' expected description 'Deploys the load testing infrastructure behind an Application Load Balancer with ECS-hosted web console, suitable for environments requiring private network access without CloudFront.', got 'ALB deployed web console (ECS) deployment for Distributed Load Testing on AWS.'
  $.workloadDeploymentPatterns[1] 'Default' expected 'Deploys a fully serverless load testing infrastructure using Fargate containers for JMeter, K6, and Locust test frameworks and executes tests across AWS regions to simulate millions of users.', got 'CloudFront deployed web console deployment for Distributed Load Testing on AWS.'
  $.workloadDeploymentPatterns[2] 'Headless' diverges likewise.

Cause 4 — same fixture step task#5, expected 200 / actual 200:
  $.workloadDeploymentPatterns[0] 'SQLHAAlwaysOn' expected description 'Builds a new AWS environment including VPC and other infrastructure components (optional), and then deploys SQL Server Always On Availability Groups (AG) across multiple Availability Zones on Windows instances.', got 'Deploy Microsoft SQL Server on Windows with an Always On availability group across two Availability Zones.'
  $.workloadDeploymentPatterns[1] 'SQLHAFCIONTAP' expected displayName 'SQL Server - FCI - FSx ONTAP', got 'SQL Server - FCI with Amazon FSx for NetApp ONTAP - Windows'.
  $.workloadDeploymentPatterns[2]..[7] diverge likewise (expected 'SQLHALinux' ...).

Cause 5 — same fixture step task#6 (cluster affects task#6 and task#7), expected 200 / actual 404:
  status: expected 200, got 404
  $.workloadDeploymentPatterns: missing — expected [{'deploymentPatternName': 'RDGWExistingVpc', 'displayName': 'Existing VPC', 'description': ' ', 'status': 'ACTIVE', 'workloadName': 'RDGW', 'workloadVersionName': '1.1.0', 'deploymentPatternVersionName': '1.1.0', 'accountConstraints': []}, {'deploymentPatternName': 'RDGWNewVpc', 'displayName': 'New VPC', 'description': 'Builds a new AWS environment (VPC and other components), and deploys Remote Desktop Gateway.', 'status': 'ACTIVE', ...}], got None.

Cause 6 — fixture launch-wizard-catalog-list-workloads step task#1, ListWorkloads, expected 200 / actual 200:
  $.workloads[1] 'SO0023' expected description 'Dynamic Image Transformation for Amazon CloudFront is a solution to provide dynamic image handling to help you maintain high-quality images on your websites.', got 'Deploy the Dynamic Image Transformation for Amazon CloudFront solution, which serves images stored in Amazon S3 through Amazon CloudFront, transformed as each request asks for them.'
  $.workloads[2] 'SAP' expected description 'AWS Launch Wizard for SAP is a service that guides you through the sizing, configuration, and deployment of SAP applications on AWS.' and documentationUrl 'https://docs.aws.amazon.com/launchwizard/latest/userguide/launch-wizard-sap.html' with no workloadOwnerDisplayName, got description 'AWS Launch Wizard for SAP guides you through sizing, configuration, and deployment of SAP applications on EC2.', documentationUrl '.../launch-wizard-sap-landing.html' and workloadOwnerDisplayName 'AWS Launch Wizard'.
  $.workloads[3]..[6] and $.workloads[3].documentationUrl diverge likewise.

Model references: smithy_query(operation=ListWorkloads,ListWorkloadDeploymentPatterns) on services/service-com-amazonaws-launchwizard-launchwizard/smithy-model/com-amazonaws-launchwizard-launchwizard.json — ListWorkloadDeploymentPatterns POST /listWorkloadDeploymentPatterns, 200, errors ResourceNotFoundException(404)/ValidationException(400)/InternalServerException(500), workloadName required @length 1..100 @pattern ^[A-Za-z][a-zA-Z0-9-_]*$; smithy_query(shape=WorkloadDeploymentPatternDataSummary,WorkloadDataSummary,ResourceNotFoundException).

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Replay trace set simparity-wire-aws-v1.
3. Cause 1: replay fixture launch-wizard-catalog-list-workload-deployment-patterns step task#2 — POST /listWorkloadDeploymentPatterns with {"workloadName":"MicrosoftActiveDirectory"}; compare each entry's displayName/description with the recorded AWS catalog text.
4. Cause 2: step task#3 — same operation with {"workloadName":"SAP"}; note the returned pattern set and order (SapNWOnAseHA present, SapNWOnAseMulti absent).
5. Cause 3: step task#4 — {"workloadName":"SO0062"}; note descriptions generated from the displayName.
6. Cause 4: step task#5 — {"workloadName":"SQL"}; note the SQLHAFCIONTAP displayName and all descriptions.
7. Cause 5: step task#6 — {"workloadName":"RDGW"}; the emulator answers HTTP 404 where AWS answers 200 with the two RDGW patterns (step task#7 repeats it).
8. Cause 6: replay fixture launch-wizard-catalog-list-workloads step task#1 — POST /listWorkloads; compare each workload's description, documentationUrl and workloadOwnerDisplayName with the recording.
