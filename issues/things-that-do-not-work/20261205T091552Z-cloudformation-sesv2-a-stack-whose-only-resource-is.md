Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__sesv2.deploy-cfn-ses-multi-region-endpoint-round-trip-and-delete
Issue-Key: cloudformation__sesv2.deploy-cfn-ses-multi-region-endpoint-round-trip-and-delete|run#8|AssertionError|assert status == "CREATE_COMPLETE", (
Issue-Commit: 0bd78cb06818d38569ce8d68192f12f730cc184b

# cloudformation__sesv2: a stack whose only resource is AWS::SES::MultiRegionEndpoint always reaches ROLLBACK_COMPLETE — the endpoint resource is never provisioned

> _Note: this issue was identified against the code base at commit `0bd78cb06818d38569ce8d68192f12f730cc184b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack (AWS::SES::MultiRegionEndpoint) / CreateMultiRegionEndpoint

## Description
One net-new root cause in CloudFormation's SESv2 resource surface.

Cause 1 of 1: the AWS::SES::MultiRegionEndpoint resource provider fails at create, so the whole stack rolls back and no SES multi-region (global) endpoint is ever provisioned from a template.

AWS: recorded behavior only for the CloudFormation side — no Smithy model covers a CFN resource type. The recording shows that a stack whose single resource is
    { "Type": "AWS::SES::MultiRegionEndpoint",
      "Properties": { "EndpointName": <name>, "Details": {"RouteDetails": [{"Region": <secondary region>}]}, "Tags": [...] } }
reaches CREATE_COMPLETE; Ref of the resource is the endpoint name; that name appears in sesv2 ListMultiRegionEndpoints; GetMultiRegionEndpoint on it leaves CREATING/PROVISIONING and settles on Status READY with EndpointName/EndpointId matching the listing and Routes equal to the set {home region, declared secondary region}; ListTagsForResource on arn:<partition>:ses:<region>:<account>:multi-region-endpoint/<name> returns the stack tag and the template tag; and after the stack is deleted GetMultiRegionEndpoint answers NotFoundException (HTTP 404) with no message at all (Message absent). Smithy for the underlying API (services/service-com-amazonaws-sesv2-simpleemailservice-v2/smithy-model/com-amazonaws-sesv2-simpleemailservice-v2.json): CreateMultiRegionEndpoint is POST /v2/email/multi-region-endpoints, success 200, required members EndpointName (length 1..64, pattern ^[\w\-_]+$) and Details, optional Tags, errors AlreadyExistsException/BadRequestException/LimitExceededException (400) and TooManyRequestsException (429); its documented contract is that the primary region is the region the call executes in and the secondary region comes from the request; GetMultiRegionEndpoint returns EndpointName, EndpointId, Routes, Status (CREATING | DELETING | FAILED | READY) and models NotFoundException at 404.

Emulator: the stack is accepted by CreateStack — so the resource type IS registered and its provider runs — but the resource create fails and the stack rolls back. The replayed DescribeStackEvents decisive rows are [('Endpoint', 'CREATE_FAILED'), ('Endpoint', 'DELETE_COMPLETE'), (<stack name>, 'ROLLBACK_COMPLETE')], i.e. the stack ends ROLLBACK_COMPLETE instead of CREATE_COMPLETE. No endpoint exists, so every downstream requirement (Ref == endpoint name, the ListMultiRegionEndpoints entry, Status READY, the two-region Routes set, the tag read on the multi-region-endpoint ARN, and the post-delete NotFoundException-with-no-message) is unreachable and ungraded. The SESv2 operation itself is NOT an unimplemented stub: services/service-com-amazonaws-sesv2-simpleemailservice-v2/src/ops/create_multi_region_endpoint.rs is fully implemented, so the failure is in the CloudFormation provider or in how it calls that operation. Hypothesis: the provider looks for the route list under the API's member name Details.RoutesDetails while the template declares Details.RouteDetails, so it invokes CreateMultiRegionEndpoint with an empty route list and is refused BadRequestException "Number of routes must be equal to 1." (the handler's ROUTE_COUNT_REFUSAL constant, create_multi_region_endpoint.rs lines 90 and 179-181), which surfaces as the resource's CREATE_FAILED.

Why: a client relying on AWS's behavior cannot provision an SES multi-region (global) endpoint through CloudFormation at all. Any template containing AWS::SES::MultiRegionEndpoint rolls back, and because rollback deletes the whole stack's resources, sibling resources declared alongside it are torn down too — a template that models global SES sending is undeployable rather than partially working. Callers also never see the resource's Ref (the endpoint name), so downstream references to it never resolve.

Fix: the CloudFormation resource provider for AWS::SES::MultiRegionEndpoint — its property mapping onto sesv2 CreateMultiRegionEndpoint (the Details route list, EndpointName, Tags), the resource's Ref/physical resource id (the endpoint name), and the delete path that must call DeleteMultiRegionEndpoint so a stack delete removes the endpoint and a later GetMultiRegionEndpoint answers 404 NotFoundException with no message.

Traces: cloudformation__sesv2.deploy-cfn-ses-multi-region-endpoint-round-trip-and-delete.

## Evidence
Failing check: cloudformation__sesv2.deploy-cfn-ses-multi-region-endpoint-round-trip-and-delete [mismatch]

Template under test (check source, replay report lines 274847-274862):
  Resources.Endpoint = { "Type": "AWS::SES::MultiRegionEndpoint",
    "Properties": { "EndpointName": {"Ref": "EndpointNameParam"},
                    "Details": {"RouteDetails": [{"Region": <secondary region>}]},
                    "Tags": [{"Key": "sim2real-mre", "Value": <endpoint name>}] } }
  Outputs.EndpointRef = { "Value": {"Ref": "Endpoint"} }

Expected (AWS, recorded): stack status CREATE_COMPLETE; Ref == the endpoint name; ListMultiRegionEndpoints contains it; GetMultiRegionEndpoint settles on Status "READY" with Routes region set == {home region, secondary region}; ListTagsForResource on arn:<partition>:ses:<region>:<account>:multi-region-endpoint/<name> returns the stack tag plus sim2real-mre; after DeleteStack, GetMultiRegionEndpoint raises NotFoundException with Message absent (None).

Actual (emulator):
    AssertionError: stack ended 'ROLLBACK_COMPLETE': [('Endpoint', 'CREATE_FAILED'), ('Endpoint', 'DELETE_COMPLETE'), ('sim2real-sesmre-stack-<suffix>', 'ROLLBACK_COMPLETE')]
(the stack name and its suffix are per-run values, not part of the requirement). The replay never got past the CREATE_COMPLETE assertion, so the CREATE_FAILED ResourceStatusReason was not captured in the report; the provider is reached (CreateStack itself is accepted, and an unregistered type would instead have been refused at CreateStack).

Supporting source: services/service-com-amazonaws-sesv2-simpleemailservice-v2/src/ops/create_multi_region_endpoint.rs lines 90 and 179-181 refuse an empty/non-singleton Details.RoutesDetails with BadRequestException "Number of routes must be equal to 1." — the likely CREATE_FAILED reason if the provider does not map the template's Details.RouteDetails onto that member.

## Steps to Reproduce
1. Pick a secondary region distinct from the home region (e.g. home us-east-1, secondary us-west-2).
2. CreateStack with a template whose only resource is AWS::SES::MultiRegionEndpoint, Properties EndpointName=<name matching ^[\\w\\-_]+$, 1..64 chars>, Details={"RouteDetails":[{"Region":"<secondary>"}]}, Tags=[{"Key":"sim2real-mre","Value":"<name>"}], and an Output of {"Ref":"Endpoint"}; tag the stack as well.
3. Poll DescribeStacks until the stack reaches a terminal status. AWS reaches CREATE_COMPLETE; the emulator reaches ROLLBACK_COMPLETE with DescribeStackEvents showing Endpoint CREATE_FAILED then Endpoint DELETE_COMPLETE. Read the Endpoint CREATE_FAILED row's ResourceStatusReason to see the underlying refusal.
4. On AWS, continue: read the stack Output (Ref) and confirm sesv2 ListMultiRegionEndpoints contains that name; poll GetMultiRegionEndpoint until Status leaves CREATING/PROVISIONING and assert READY with Routes == {home region, secondary}; ListTagsForResource on arn:<partition>:ses:<region>:<account>:multi-region-endpoint/<name> returns both tags.
5. DeleteStack and confirm GetMultiRegionEndpoint then raises NotFoundException with no Message.
