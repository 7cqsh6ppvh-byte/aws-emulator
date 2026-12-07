Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appconfig__ssm.replicate-to-ssm-document-rejected-when-the-document-name-is-taken
Issue-Key: appconfig__ssm.replicate-to-ssm-document-rejected-when-the-document-name-is-taken|run#14|AssertionError|assert (code, message) == (
Issue-Commit: e4019b444e53984e9b44ba7dfce251a6b6a0711a

# appconfig CreateDeploymentStrategy with ReplicateTo=SSM_DOCUMENT substitutes its own refusal message instead of relaying the Systems Manager DocumentAlreadyExists failure

> _Note: this issue was identified against the code base at commit `e4019b444e53984e9b44ba7dfce251a6b6a0711a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDeploymentStrategy

## Description
Cause 1 of 1: the BadRequestException AppConfig raises when ReplicateTo=SSM_DOCUMENT collides with an existing SSM document carries the wrong message text. Failing check: appconfig__ssm.replicate-to-ssm-document-rejected-when-the-document-name-is-taken.

AWS: Smithy (services/service-com-amazonaws-appconfig-amazonappconfig): CreateDeploymentStrategy POST /deploymentstrategies, errors BadRequestException (client, httpError 400), InternalServerException, ServiceQuotaExceededException; input members Name (@length 1..64), ReplicateTo (enum NONE|SSM_DOCUMENT). The model does not spell out the collision message, so this is recorded behavior: when ReplicateTo=SSM_DOCUMENT and a Systems Manager document already holds the requested strategy Name, AppConfig does not author its own text — it relays the downstream Systems Manager failure verbatim inside a 400 BadRequestException whose message template is

  "Document with same name <Name> already exists (Service: AWSSimpleSystemsManagement; Status Code: 400; Error Code: DocumentAlreadyExists; Request ID: <request-id>; Proxy: null)"

Fixed text (a requirement): "Document with same name ", " already exists (Service: AWSSimpleSystemsManagement; Status Code: 400; Error Code: DocumentAlreadyExists; Request ID: ", "; Proxy: null)". Variable parts: <Name> is the Name member of the request, and <request-id> is the per-call downstream request id (a per-run value, not part of the requirement — the check normalizes it). The error code (BadRequestException) and the 400 status already match.

Emulator: the same call answers BadRequestException with a locally authored message, "Deployment strategy with name <Name> already exists as a Systems Manager document" — AppConfig-flavoured prose with no relayed Service/Status Code/Error Code/Request ID/Proxy envelope and no "Document with same name ..." lead. Replay detail: `AssertionError: replicating onto a taken document name answered ('BadRequestException', 'Deployment strategy with name sim2real-xsvc-ds-258fb4b50947 already exists as a Systems Manager document')`.

Why: clients and operators distinguish the two reasons a strategy name can be refused — an AppConfig-side duplicate strategy versus an SSM-side document name collision — by matching the relayed envelope (notably "Error Code: DocumentAlreadyExists" and "Service: AWSSimpleSystemsManagement"). The behavioral corpus itself shows harnesses grepping that relayed text (the same check's CreateDeploymentStrategy retry helper keys off "Error Code: ThrottlingException" in the message). Against the emulator every such matcher fails, so retry/branch logic built on relayed SSM codes either loops, mis-classifies the collision as an AppConfig duplicate, or surfaces the failure to the user instead of renaming the document.

Fix: belongs in the CreateDeploymentStrategy handler's ReplicateTo=SSM_DOCUMENT replication path in the appconfig service crate — specifically the branch that detects the existing SSM document and builds the BadRequestException. The refusal must be constructed from the relayed Systems Manager error (code DocumentAlreadyExists, status 400, service AWSSimpleSystemsManagement, the downstream request id) rather than from an AppConfig-authored string; the surrounding behavior the check also asserts (no strategy created, document untouched, and success once the document is deleted) is correct and must stay.

Traces: appconfig__ssm.replicate-to-ssm-document-rejected-when-the-document-name-is-taken.

## Evidence
Expected (AWS, recorded): ClientError Code='BadRequestException', HTTP 400, Message='Document with same name <Name> already exists (Service: AWSSimpleSystemsManagement; Status Code: 400; Error Code: DocumentAlreadyExists; Request ID: <request-id>; Proxy: null)'.
Actual (emulator): Code='BadRequestException' (matches), Message='Deployment strategy with name <Name> already exists as a Systems Manager document'.
Suite report: ### appconfig__ssm -> [mismatch] appconfig__ssm.replicate-to-ssm-document-rejected-when-the-document-name-is-taken, AssertionError at check line 123: "replicating onto a taken document name answered ('BadRequestException', 'Deployment strategy with name sim2real-xsvc-ds-258fb4b50947 already exists as a Systems Manager document')" (the id suffix in that name is a per-run generated value, not part of the requirement).

## Steps to Reproduce
1. ssm.create_document(Name=N, DocumentType='Command', DocumentFormat='JSON', Content=<a valid schemaVersion 2.2 command doc>) and poll ssm.describe_document(Name=N) until DocumentType=='Command'.
2. appconfig.create_deployment_strategy(Name=N, DeploymentDurationInMinutes=0, GrowthFactor=100.0, FinalBakeTimeInMinutes=0, ReplicateTo='NONE') -> succeeds.
3. appconfig.create_deployment_strategy(Name=N, DeploymentDurationInMinutes=0, GrowthFactor=100.0, FinalBakeTimeInMinutes=0, ReplicateTo='SSM_DOCUMENT') -> refused.
4. Inspect the ClientError: the code is BadRequestException as expected, but the message is the emulator's own 'Deployment strategy with name N already exists as a Systems Manager document' instead of AWS's relayed 'Document with same name N already exists (Service: AWSSimpleSystemsManagement; Status Code: 400; Error Code: DocumentAlreadyExists; Request ID: ...; Proxy: null)'.
