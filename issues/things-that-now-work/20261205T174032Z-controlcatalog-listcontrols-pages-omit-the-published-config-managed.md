Issue-Source: trace-sweep-divergence
Issue-Trace: controlcatalog-catalog-list-controls-aws-config-configrule
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: controlcatalog-catalog-list-controls-aws-config-configrule controlcatalog-catalog-list-controls-aws-securityhub-securitycontrol
Issue-Shape-Id: com.amazonaws.controlcatalog#ControlCatalog
Issue-Key: controlcatalog|ListControls|2xx->2xx|$.Controls[*]
Issue-Commit: 431d72cc0e8911bf313ed107390b1b61b6b93bb6

# controlcatalog ListControls pages omit the published Config managed-rule controls entirely

> _Note: this issue was identified against the code base at commit `431d72cc0e8911bf313ed107390b1b61b6b93bb6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListControls

## Description
Cause 1 of 1: ListControls answers 200 but the returned Controls page carries no element where the published catalog has one, so the whole AWS::Config::ConfigRule slice of the control catalog is effectively unreachable through pagination. This is by far the largest cluster in the replay (1186 affected steps across the fixture).

AWS: Smithy: ListControls (POST /list-controls, 200) returns ListControlsResponse with member Controls (target Controls, @required, list of ControlSummary), and is @paginated {inputToken: NextToken, outputToken: NextToken, pageSize: MaxResults, items: Controls} with MaxResults @range min 1 max 100. ControlSummary requires Arn (ControlArn, @length 34..2048, @pattern ^arn:(aws(?:[-a-z]*)?):(controlcatalog|controltower):[a-zA-Z0-9-]*::control/[0-9a-zA-Z_\-]+$), Name and Description, and additionally carries Aliases, Behavior, Severity, ParameterRequirementSummary, Implementation, CreateTime, GovernedResources and GovernedProviders. Recorded behavior: for a ListControls request filtered to Implementation type AWS::Config::ConfigRule, each page of the published catalog is non-empty and every page position holds a real catalog ControlSummary - e.g. the entry with Aliases ['CONFIG.ELASTICLOADBALANCING.DT.5'], Behavior DETECTIVE, Severity MEDIUM, Implementation {Type: AWS::Config::ConfigRule, Identifier: ALB_HTTP_DROP_INVALID_HEADER_ENABLED}, GovernedResources ['AWS::ElasticLoadBalancingV2::LoadBalancer'], GovernedProviders ['AWS']. The general requirement is that walking the NextToken chain enumerates every published control for the requested filter, in a stable order, with no page position left unfilled.

Emulator: status 200, but the response body has no element at the asserted page position ($.Controls[0]: missing, got None) - i.e. the page the emulator serves for that point in the NextToken walk does not contain the published control that belongs there. The same divergence recurs over 1186 replayed steps of this fixture, so the emulator's paged enumeration of the Config-managed-rule control set does not reproduce the published catalog's contents at all.

Why: A client that enumerates ListControls to discover which AWS Config managed rules are available as Control Catalog controls (to map alias -> control ARN, to pick controls to enable, or to audit coverage) sees a truncated or differently paginated catalog and silently concludes that controls such as ALB_HTTP_DROP_INVALID_HEADER_ENABLED do not exist. Downstream enable/describe calls are then never made, and compliance tooling reports false gaps while the request looks successful (200).

Fix: The ListControls handler's state/seed data and its pagination code: the control inventory it enumerates must be the published Config-managed-rule control set, and the NextToken walk must yield every member of it in a stable order rather than leaving page positions empty.

Traces: controlcatalog-catalog-list-controls-aws-config-configrule#task#7 (representative of a 1186-step cluster; other members include task#9 through task#33).

## Evidence
Expected: 200 with $.Controls[0] = the published ControlSummary (Aliases ['CONFIG.ELASTICLOADBALANCING.DT.5'], Arn arn:aws:controlcatalog:::control/3zmcr7k70jd9p67y5h1gksa26, Behavior DETECTIVE, Severity MEDIUM, ParameterRequirementSummary NONE, Implementation {Type: AWS::Config::ConfigRule, Identifier: ALB_HTTP_DROP_INVALID_HEADER_ENABLED}, GovernedResources ['AWS::ElasticLoadBalancingV2::LoadBalancer'], GovernedProviders ['AWS']).
Actual: 200 with no element at that page position - replay reports "$.Controls[0]: missing (expected {...}, got None)".
Cluster: verdict mismatch, expected_status 200, actual_status 200, affected_count 1186, divergence_key service=controlcatalog|ListControls|status=200->200|keys=$.Controls[0].
The ARN values above are examples from one recording; the requirement is that the page position is filled from the published catalog, not that these literal ids appear.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture controlcatalog-catalog-list-controls-aws-config-configrule and stop at step task#7 (POST /list-controls with the AWS::Config::ConfigRule implementation filter, walking NextToken).
3. Compare $.Controls against the recorded page: the emulator's response has no element at index 0 where the recording has a published ControlSummary.
4. The same comparison fails on the other 1185 steps of the cluster (task#9 .. task#33 and onward).
