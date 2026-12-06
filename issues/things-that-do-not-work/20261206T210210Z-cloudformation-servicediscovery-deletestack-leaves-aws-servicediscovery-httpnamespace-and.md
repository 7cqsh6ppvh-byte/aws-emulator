Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__servicediscovery.deploy-http-namespace-service-instance-lifecycle cloudformation__servicediscovery.deploy-public-dns-namespace-lifecycle
Issue-Key: cloudformation__servicediscovery.deploy-http-namespace-service-instance-lifecycle|expect_error#34|AssertionError|raise AssertionError(f"expected {code} but the call succeeded: {result!r}")
Issue-Key: cloudformation__servicediscovery.deploy-public-dns-namespace-lifecycle|expect_error#17|AssertionError|raise AssertionError(f"expected {code} but the call succeeded: {result!r}")
Issue-Commit: d5c4608db9a92913948a40baac4a356d79d4d0d4

# cloudformation__servicediscovery: DeleteStack leaves AWS::ServiceDiscovery::HttpNamespace and ::PublicDnsNamespace behind — GetNamespace still answers 200 after DELETE_COMPLETE instead of 404 NamespaceNotFound

> _Note: this issue was identified against the code base at commit `d5c4608db9a92913948a40baac4a356d79d4d0d4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteStack

## Description
Two net-new root causes, grounded in the two failing checks of service group cloudformation__servicediscovery that the suite marks neither ALREADY FILED nor OWNED. The same teardown gap for the PRIVATE DNS namespace type is already filed under the other service group as 20261206T194302Z-cloudformation-route53-servicediscovery-deletestack-leaves-the-aws-servicediscovery.md (and 20261117T145616Z-cloudformation-route53-servicediscovery-deletehostedzone-on-a-zone-owned.md owns a different Route 53 refusal); neither of those open issues carries the replay key of the two checks below, and neither covers the HTTP or DNS_PUBLIC namespace types, so they are filed here.

=== Cause 1 of 2: a CloudFormation stack containing an AWS::ServiceDiscovery::HttpNamespace reaches DELETE_COMPLETE while the Cloud Map HTTP namespace it created is still live. ===
Failing check ids for this cause: cloudformation__servicediscovery.deploy-http-namespace-service-instance-lifecycle

AWS: Smithy (com.amazonaws.servicediscovery, route53autonaming-v20170314) models GetNamespace with required input member Id (target Arn, @length 0..255) and errors InvalidInput (client, HTTP 400) and NamespaceNotFound (client, HTTP 404, documented "No namespace exists with the specified ID."); DeleteNamespace (errors DuplicateRequest 409, InvalidInput 400, NamespaceNotFound 404, ResourceInUse 409) is the delete path CloudFormation drives for the AWS::ServiceDiscovery::*Namespace resource types. Recorded behavior for the composition: once DeleteStack on a stack holding Namespace + Service (+ Instance) reaches DELETE_COMPLETE, GetService(Id=<the stack's Service Ref>) is refused ServiceNotFound with an EMPTY Message AND GetNamespace(Id=<the stack's Namespace Ref>) is refused NamespaceNotFound with an EMPTY Message. In both refusals the error code and the empty Message are the fixed requirement; the only variable part is the namespace/service id taken from the request.

Emulator: the create, update and service-teardown halves are faithful — the stack reaches CREATE_COMPLETE, ListNamespaces NAME EQ <ns name> reports exactly the stack's namespace with Type HTTP, ListServices/ListInstances match the Refs, an update dropping the Instance yields InstanceNotFound while GetService still answers, DeleteStack reaches DELETE_COMPLETE, and GetService(Id=<service id>) is then correctly refused ServiceNotFound. Only the namespace survives: GetNamespace(Id=<ns id>) answers HTTPStatusCode 200 with the full record still present — {'Namespace': {'Id': <ns id>, 'Arn': 'arn:aws:servicediscovery:<region>:<account>:namespace/<ns id>', 'Name': <ns name>, 'Type': 'HTTP', 'ServiceCount': 0, 'Properties': {'DnsProperties': {'SOA': {'TTL': 0}}, 'HttpProperties': {'HttpName': <ns name>}}, ...}} — so the check fails with `AssertionError: expected NamespaceNotFound but the call succeeded: {...}`. ServiceCount 0 shows the contained Service/Instance were torn down, so it is specifically the namespace resource that stack delete never deletes.

=== Cause 2 of 2: a CloudFormation stack containing an AWS::ServiceDiscovery::PublicDnsNamespace reaches DELETE_COMPLETE while the Cloud Map DNS_PUBLIC namespace it created is still live. ===
Failing check ids for this cause: cloudformation__servicediscovery.deploy-public-dns-namespace-lifecycle

AWS: same model surface as above — GetNamespace answers 404 NamespaceNotFound (empty Message, per the recording) for an id whose namespace no longer exists, and the stack's delete must drive DeleteNamespace for the AWS::ServiceDiscovery::PublicDnsNamespace resource, which also removes the public hosted zone Cloud Map created for it (the zone id the namespace reports as Properties.DnsProperties.HostedZoneId and the template exposes via Fn::GetAtt HostedZoneId).

Emulator: the create half is faithful — CREATE_COMPLETE, ListNamespaces NAME EQ <ns name> == [(Ref, GetAtt Arn, 'DNS_PUBLIC')], and GetNamespace's Properties.DnsProperties.HostedZoneId equals the GetAtt HostedZoneId output. After DeleteStack reaches DELETE_COMPLETE, GetNamespace(Id=<ns id>) still answers HTTPStatusCode 200 with {'Namespace': {..., 'Type': 'DNS_PUBLIC', 'ServiceCount': 0, 'Properties': {'DnsProperties': {'HostedZoneId': <zone id>, 'SOA': {'TTL': 0}}, 'HttpProperties': {'HttpName': <ns name>}}, ...}} instead of the modeled 404, failing with `AssertionError: expected NamespaceNotFound but the call succeeded: {...}`. Hypothesis: the public-DNS namespace's generated hosted zone is leaked in Route 53 state at the same time, since the namespace record that references it is never removed (not asserted by this check).

Why (both causes): teardown is the half of infrastructure-as-code that frees names. A client that deletes the stack and re-deploys it, or creates another namespace with the same HTTP/DNS name, gets a conflict against a resource CloudFormation reported as gone; and no caller can distinguish a deleted namespace from a live one, because GetNamespace keeps serving 200 for an id that belongs to no stack. For DNS_PUBLIC the hosted-zone name stays taken too.

Fix (both causes): the CloudFormation resource providers for AWS::ServiceDiscovery::HttpNamespace and AWS::ServiceDiscovery::PublicDnsNamespace — their delete action must drive the servicediscovery DeleteNamespace path (including removal of the Cloud Map-created hosted zone for the public-DNS type) before the stack settles DELETE_COMPLETE; and servicediscovery's GetNamespace handler/state must refuse a deleted namespace id with HTTP 404, Error.Code 'NamespaceNotFound' and an empty Error.Message rather than serving the stale record. The same state backs ListNamespaces' NAME filter. Note the sibling AWS::ServiceDiscovery::Service provider already deletes correctly in the HTTP check, so the gap is in the namespace providers / namespace state, not in stack delete generally.

Traces: cloudformation__servicediscovery.deploy-http-namespace-service-instance-lifecycle (mismatch), cloudformation__servicediscovery.deploy-public-dns-namespace-lifecycle (mismatch).

## Evidence
Behavioral suite simparity-behavioral-aws-v1, service group cloudformation__servicediscovery: 1/3 checks passed, 2 failed. Neither failure is marked ALREADY FILED or OWNED.

Cause 1 — cloudformation__servicediscovery.deploy-http-namespace-service-instance-lifecycle:
  File "check_cloudformation__servicediscovery_deploy_http_namespace_service_instance_lifecycle.py", line 252, in run
      expect_error(lambda: sd.get_namespace(Id=namespace_id), *gone)
  File "...", line 157, in expect_error
      raise AssertionError(f"expected {code} but the call succeeded: {result!r}")
  AssertionError: expected NamespaceNotFound but the call succeeded: {'Namespace': {'Id': 'ns-9ndgb9buxcptyirn', 'Arn': 'arn:aws:servicediscovery:us-west-2:000000000000:namespace/ns-9ndgb9buxcptyirn', 'ResourceOwner': '000000000000', 'Name': 'sim2real-behav-cfnhttp-1915f252430b', 'Type': 'HTTP', 'ServiceCount': 0, 'Properties': {'DnsProperties': {'SOA': {'TTL': 0}}, 'HttpProperties': {'HttpName': 'sim2real-behav-cfnhttp-1915f252430b'}}, 'CreateDate': ...}, 'ResponseMetadata': {'HTTPStatusCode': 200, ...}}
  Reached only after GetService(Id=<service id>) was correctly refused ServiceNotFound with an empty Message.

Cause 2 — cloudformation__servicediscovery.deploy-public-dns-namespace-lifecycle:
  File "check_cloudformation__servicediscovery_deploy_public_dns_namespace_lifecycle.py", line 189, in run
      expect_error(lambda: sd.get_namespace(Id=namespace_id), *gone)
  File "...", line 132, in expect_error
      raise AssertionError(f"expected {code} but the call succeeded: {result!r}")
  AssertionError: expected NamespaceNotFound but the call succeeded: {'Namespace': {'Id': 'ns-ll5ctjlni86czd8q', 'Arn': 'arn:aws:servicediscovery:us-west-2:000000000000:namespace/ns-ll5ctjlni86czd8q', 'ResourceOwner': '000000000000', 'Name': 'sim2real-behav-cfnpub-e57b7feb4f42.example', 'Type': 'DNS_PUBLIC', 'ServiceCount': 0, 'Properties': {'DnsProperties': {'HostedZoneId': 'ZCB99GWZS5Y261P', 'SOA': {'TTL': 0}}, 'HttpProperties': {'HttpName': 'sim2real-behav-cfnpub-e57b7feb4f42.example'}}, 'CreateDate': ...}, 'ResponseMetadata': {'HTTPStatusCode': 200, ...}}

The namespace ids, namespace names, hosted-zone ids, account, region and timestamps above are per-run values; the requirement is the HTTP status, the error code and the (empty) message.

Expected (AWS, as recorded) after DeleteStack reaches DELETE_COMPLETE, for both the HTTP and the DNS_PUBLIC namespace:
  servicediscovery GetNamespace(Id=<the stack's Namespace Ref>) -> HTTP 404, Error.Code 'NamespaceNotFound', Error.Message '' (empty)

Actual (emulator): HTTP 200 with the namespace still fully described (ServiceCount 0; for DNS_PUBLIC the DnsProperties.HostedZoneId still populated).

What succeeded before each divergence (so the gap is in namespace delete, not setup): CreateStack -> CREATE_COMPLETE; Outputs Refs/GetAtt Arns present and matching ListNamespaces/ListServices/ListInstances; for HTTP, the instance-dropping UpdateStack -> UPDATE_COMPLETE with GetInstance refused InstanceNotFound and GetService still answering; DeleteStack -> DELETE_COMPLETE; for HTTP, GetService then refused ServiceNotFound.

## Steps to Reproduce
1. Boot the emulator built from this checkout and replay cloudformation__servicediscovery.deploy-http-namespace-service-instance-lifecycle and cloudformation__servicediscovery.deploy-public-dns-namespace-lifecycle.
2. Cause 1: cloudformation CreateStack with Resources {Namespace: AWS::ServiceDiscovery::HttpNamespace (Name=<ns>), Service: AWS::ServiceDiscovery::Service (NamespaceId={Ref:Namespace}), Instance: AWS::ServiceDiscovery::Instance (ServiceId={Ref:Service}, InstanceAttributes={AWS_INSTANCE_IPV4:'192.0.2.44'})} and Outputs NamespaceRef/NamespaceArn/ServiceRef/ServiceArn/InstanceRef; wait CREATE_COMPLETE.
3. UpdateStack with the same template minus the Instance resource; wait UPDATE_COMPLETE (GetInstance is then refused InstanceNotFound, GetService still answers).
4. DeleteStack and poll DescribeStacks until DELETE_COMPLETE.
5. servicediscovery GetService(Id=<ServiceRef>) -> correctly refused ServiceNotFound. Then servicediscovery GetNamespace(Id=<NamespaceRef>): observe HTTP 200 with the namespace still described. Expected HTTP 404, Error.Code 'NamespaceNotFound', Error.Message ''.
6. Cause 2: cloudformation CreateStack with a single resource Namespace of type AWS::ServiceDiscovery::PublicDnsNamespace (Name=<ns>.example) and Outputs NamespaceRef={Ref:Namespace}, NamespaceArn={Fn::GetAtt:[Namespace,Arn]}, NamespaceHostedZoneId={Fn::GetAtt:[Namespace,HostedZoneId]}; wait CREATE_COMPLETE and confirm ListNamespaces NAME EQ <ns>.example reports (Ref, Arn, 'DNS_PUBLIC') and GetNamespace's DnsProperties.HostedZoneId equals the GetAtt output.
7. DeleteStack, wait DELETE_COMPLETE, then servicediscovery GetNamespace(Id=<NamespaceRef>): observe HTTP 200 with the DNS_PUBLIC namespace still described. Expected HTTP 404, Error.Code 'NamespaceNotFound', Error.Message ''.
