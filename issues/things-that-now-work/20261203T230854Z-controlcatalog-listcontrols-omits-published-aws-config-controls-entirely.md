Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-controls-aws-config-configrule controlcatalog-catalog-list-controls-aws-securityhub-securitycontrol
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[*]
Issue-Commit: 6023709c53023837027d933f256c97e8f94df97a

# controlcatalog ListControls omits published AWS Config controls entirely from catalog pages

> _Note: this issue was identified against the code base at commit `6023709c53023837027d933f256c97e8f94df97a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListControls

## Description
ONE cause.

Cause 1 of 1: ListControls returns a page that contains none of the published controls the request selected.

AWS: ListControls (Smithy: com.amazonaws.controlcatalog#ListControls, POST /list-controls, output ListControlsResponse.Controls is @required, paginated items=Controls, pageSize=MaxResults 1..100) returns the AWS-published control catalog. Each element is a ControlSummary whose Arn, Name and Description are @required and whose Arn must match ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$. The catalog content itself is recorded behavior only: the fixture records that a page selected with the AWS::Config::ConfigRule implementation filter contains the published AWS Config controls, e.g. a ControlSummary with Implementation {Type: AWS::Config::ConfigRule, Identifier: ACM_PCA_ROOT_CA_DISABLED}, Aliases [CONFIG.ACM-PCA.DT.1], Behavior DETECTIVE and ParameterRequirementSummary OPTIONAL. The requirement is that every control AWS publishes for that filter is present in the paged result, keyed by its published Arn and Aliases.

Emulator: the replayed response is HTTP 200 but the expected element is absent at that position - the replay reports `$.Controls[0]: missing (expected {... 'Implementation': {'Identifier': 'ACM_PCA_ROOT_CA_DISABLED', ...}}, got None)`. The emulator's Controls list does not contain the published entry at all, so the page is short of the catalog it is supposed to serve. This is the single largest cluster in the corpus: 1213 replayed steps of the fixture collapse into it.

Why: a client that enumerates ListControls to build an inventory of available controls (the normal use - Control Tower / Audit Manager style catalog browsing, or resolving an alias such as CONFIG.ACM-PCA.DT.1 to a control ARN before calling GetControl or EnableControl) sees a catalog that silently lacks most published controls. Lookups by alias fail, counts are wrong, and code that pages until NextToken is absent concludes the control does not exist rather than erroring, so the failure is invisible.

Fix: the controlcatalog ListControls handler and the control-catalog seed data it pages over (services/service-com-amazonaws-controlcatalog-controlcatalog) - the catalog state must be populated from the published control set and ListControls must page over all of it rather than over a partial locally authored table.

Traces: fixture controlcatalog-catalog-list-controls-aws-config-configrule, step task#6 (1213 affected steps clustered here).

Related open issues describe the same locally-authored-catalog pattern for other operations but none of them covers ListControls: 20261030T021409Z-controlcatalog-listcommoncontrols-returns-an-empty-commoncontrols-list-for-every--r2.md, 20261129T210722Z-controlcatalog-listcommoncontrols-serves-a-locally-minted-common-control.md, 20261129T210722Z-controlcatalog-listcontrolmappings-substitutes-and-truncates-published-mappings-for.md, 20261203T002412Z-controlcatalog-catalog-data-is-locally-authored-across-listdomains.md.

## Evidence
Step controlcatalog-catalog-list-controls-aws-config-configrule#task#6, verdict mismatch, expected status 200 / actual status 200.
Expected: $.Controls[0] = {'Aliases': ['CONFIG.ACM-PCA.DT.1'], 'Arn': 'arn:aws:controlcatalog:::control/dko768m656poh0kaq5f16xyzs', 'Behavior': 'DETECTIVE', 'CreateTime': 1697068800.0, 'Description': 'Checks if AWS Private Certificate Authority (AWS Private CA) has a root CA that is disabled. The rule is NON_COMPLIANT for root CAs with status that is not DISABLED.', 'GovernedProviders': ['AWS'], 'GovernedResources': ['AWS::ACMPCA::CertificateAuthority'], 'Implementation': {'Identifier': 'ACM_PCA_ROOT_CA_DISABLED', 'Type': 'AWS::Config::ConfigRule'}, 'Name': 'Checks if AWS Private Certificate Authority (AWS Private CA) has a root CA that is disabled', 'ParameterRequirementSummary': 'OPTIONAL', 'Severity': 'LOW'}
Actual: None (element absent from the emulator's Controls list).
Cluster size: affected_count 1213.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture controlcatalog-catalog-list-controls-aws-config-configrule and stop at step task#6 (POST /list-controls with the AWS::Config::ConfigRule implementation filter and the recorded MaxResults/NextToken).
3. Compare the response's Controls list against the recorded one: the published entries, starting with the ACM_PCA_ROOT_CA_DISABLED control, are missing.
