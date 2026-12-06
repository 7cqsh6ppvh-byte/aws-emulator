Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__route53__servicediscovery.deploy-private-dns-namespace-hosted-zone-teardown
Issue-Key: cloudformation__route53__servicediscovery.deploy-private-dns-namespace-hosted-zone-teardown|expect_error#26|AssertionError|raise AssertionError(f"expected {code} but the call succeeded: {result!r}")
Issue-Commit: 7386f1230cfaf94ffa815b4ab0690c1c89b63b61

# cloudformation__route53__servicediscovery: DeleteStack leaves the AWS::ServiceDiscovery::PrivateDnsNamespace behind — GetNamespace still answers 200 after DELETE_COMPLETE instead of 404 NamespaceNotFound

> _Note: this issue was identified against the code base at commit `7386f1230cfaf94ffa815b4ab0690c1c89b63b61`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeleteStack

## Description
One net-new root cause, grounded in the one failing check of this service group that the suite marks neither ALREADY FILED nor OWNED (the group's other failure is OWNED by 20261117T145616Z-cloudformation-route53-servicediscovery-deletehostedzone-on-a-zone-owned.md).

=== Cause 1 of 1: a CloudFormation stack containing an AWS::ServiceDiscovery::PrivateDnsNamespace reaches DELETE_COMPLETE while the Cloud Map namespace it created is still live: servicediscovery GetNamespace(Id=<the stack's Ref>) answers HTTP 200 with the full Namespace (Type DNS_PRIVATE, ServiceCount 0, DnsProperties.HostedZoneId still set) instead of the modeled 404 NamespaceNotFound, so the namespace resource is never deleted by stack teardown. ===

Failing check ids for this cause: cloudformation__route53__servicediscovery.deploy-private-dns-namespace-hosted-zone-teardown

AWS: Smithy (com.amazonaws.servicediscovery, route53autonaming-v20170314) GetNamespace takes required Id (Arn, length 0..255) and is modeled with errors InvalidInput (400) and NamespaceNotFound (404); NamespaceNotFound is a client error, HTTP 404, carrying a Message member, documented "No namespace exists with the specified ID." DeleteNamespace (errors DuplicateRequest 409, InvalidInput 400, NamespaceNotFound 404, ResourceInUse 409) is the delete path CloudFormation drives for AWS::ServiceDiscovery::PrivateDnsNamespace, which also removes the private hosted zone Cloud Map created for it. Recorded behavior for the composition: after DeleteStack on a stack holding Namespace + Service + Instance reaches DELETE_COMPLETE, GetNamespace on the namespace id is refused NamespaceNotFound with an EMPTY Message (the recording asserts code 'NamespaceNotFound' and message '' — the error code and the empty message are the fixed requirement; the namespace id in the request is the only variable part), ListNamespaces filtered NAME EQ <namespace name> reports no namespaces, and route53 GetHostedZone on the namespace's HostedZoneId is refused NoSuchHostedZone with the message 'No hosted zone found with ID: <that zone id>' (fixed text 'No hosted zone found with ID: ' plus the zone id from the request).

Emulator: the create side is faithful — the stack reaches CREATE_COMPLETE, Outputs carry the Namespace/Service Refs, ListNamespaces reports exactly the stack's namespace, GetNamespace reports Type DNS_PRIVATE with a real DnsProperties.HostedZoneId, and DiscoverInstances returns the registered instance with AWS_INSTANCE_IPV4=192.0.2.77. DeleteStack then reaches DELETE_COMPLETE, but the namespace survives it: GetNamespace(Id=<ns id>) answers HTTPStatusCode 200 with {'Namespace': {'Id': <ns id>, 'Arn': 'arn:aws:servicediscovery:<region>:<account>:namespace/<ns id>', 'Name': <ns name>, 'Type': 'DNS_PRIVATE', 'ServiceCount': 0, 'Properties': {'DnsProperties': {'HostedZoneId': <zone id>, 'SOA': {'TTL': 0}}, 'HttpProperties': {'HttpName': <ns name>}}, ...}. The check fails with `AssertionError: expected NamespaceNotFound but the call succeeded: {...}` at check line 188. Because the call succeeded, the two follow-on requirements (ListNamespaces no longer listing the name, and route53 GetHostedZone refusing the namespace's zone with NoSuchHostedZone) were never reached and remain unverified. ServiceCount 0 shows the contained Service/Instance were torn down, so it is specifically the namespace (and its hosted zone) that stack delete does not delete.

Why: teardown is the half of infrastructure-as-code that frees names. A client that deletes the stack and re-deploys it (or creates another namespace with the same DNS name) gets a conflict against a resource CloudFormation reported as gone, and no caller can tell a deleted namespace from a live one — GetNamespace keeps answering 200 for an id that no longer exists in any stack. Cloud Map's private hosted zone is leaked in Route 53 at the same time, so the zone name stays taken too.

Fix: the CloudFormation resource provider for AWS::ServiceDiscovery::PrivateDnsNamespace — its delete action must drive the servicediscovery DeleteNamespace path (and that path's removal of the Cloud Map-created private hosted zone from Route 53 state) before the stack settles DELETE_COMPLETE; and servicediscovery's GetNamespace handler/state must refuse a deleted namespace id with 404 NamespaceNotFound and an empty Message rather than serving the stale record. ListNamespaces' name filter reads the same state.

Traces: cloudformation__route53__servicediscovery.deploy-private-dns-namespace-hosted-zone-teardown (verdict: mismatch).

## Evidence
Behavioral suite simparity-behavioral-aws-v1, service group cloudformation__route53__servicediscovery: 0/2 checks passed. One failure is OWNED (deploy-private-dns-namespace-hosted-zone-delete-rejected); this one is not.

Failing check: cloudformation__route53__servicediscovery.deploy-private-dns-namespace-hosted-zone-teardown

  File "check_cloudformation__route53__servicediscovery_deploy_private_dns_namespace_hosted_zone_teardown.py", line 188, in run
      expect_error(lambda: sd.get_namespace(Id=namespace_id), *_NAMESPACE_GONE)
  File "...", line 105, in expect_error
      raise AssertionError(f"expected {code} but the call succeeded: {result!r}")
  AssertionError: expected NamespaceNotFound but the call succeeded: {'Namespace': {'Id': 'ns-r5wz3stmbf57p2pm', 'Arn': 'arn:aws:servicediscovery:us-west-2:000000000000:namespace/ns-r5wz3stmbf57p2pm', 'ResourceOwner': '000000000000', 'Name': 'sim2real-behav-cfnpdns-e4adbd229605.example.com', 'Type': 'DNS_PRIVATE', 'ServiceCount': 0, 'Properties': {'DnsProperties': {'HostedZoneId': 'ZQI2SML7F9AG442', 'SOA': {'TTL': 0}}, 'HttpProperties': {'HttpName': 'sim2real-behav-cfnpdns-e4adbd229605.example.com'}}, 'CreateDate': ...}, 'ResponseMetadata': {'HTTPStatusCode': 200, ...}}

The namespace id, namespace name, hosted-zone id, account and region above are per-run values; the requirement is the status and error code.

Expected (AWS, as recorded), after DeleteStack reaches DELETE_COMPLETE:
  - servicediscovery GetNamespace(Id=<ns id>) -> HTTP 404, Error.Code 'NamespaceNotFound', Error.Message '' (empty)
  - servicediscovery ListNamespaces(Filters=[{Name:'NAME', Values:[<ns name>], Condition:'EQ'}]) -> no namespaces
  - route53 GetHostedZone(Id=<the namespace's DnsProperties.HostedZoneId>) -> Error.Code 'NoSuchHostedZone', Error.Message 'No hosted zone found with ID: <that zone id>'

Actual (emulator): GetNamespace answers HTTP 200 with the namespace still present (ServiceCount 0, HostedZoneId still populated). The ListNamespaces and GetHostedZone assertions were therefore never executed.

What succeeded before the divergence (so the gap is in stack delete / namespace state, not setup): CreateStack(Vpc + AWS::ServiceDiscovery::PrivateDnsNamespace + ::Service + ::Instance) -> CREATE_COMPLETE; Outputs NamespaceRef/ServiceRef present; ListNamespaces NAME EQ <ns name> == [<ns id>]; GetNamespace Type 'DNS_PRIVATE' with a non-empty DnsProperties.HostedZoneId; DiscoverInstances(NamespaceName, ServiceName, HealthStatus='ALL') returned the instance with AWS_INSTANCE_IPV4 == '192.0.2.77'; DeleteStack -> DELETE_COMPLETE.

## Steps to Reproduce
1. Boot the emulator built from this checkout and replay cloudformation__route53__servicediscovery.deploy-private-dns-namespace-hosted-zone-teardown.
2. cloudformation: CreateStack with a template containing an AWS::EC2::VPC, an AWS::ServiceDiscovery::PrivateDnsNamespace (Name=<ns>.example.com, Vpc={Ref:Vpc}), an AWS::ServiceDiscovery::Service (NamespaceId={Ref:Namespace}, DnsConfig.DnsRecords=[{Type:'A', TTL:60}]) and an AWS::ServiceDiscovery::Instance (InstanceAttributes={AWS_INSTANCE_IPV4:'192.0.2.77'}), with Outputs NamespaceRef={Ref:Namespace} and ServiceRef={Ref:Service}; wait for CREATE_COMPLETE.
3. Read NamespaceRef from DescribeStacks Outputs; confirm servicediscovery GetNamespace(Id=<that id>) reports Type DNS_PRIVATE with a DnsProperties.HostedZoneId, and DiscoverInstances returns the instance.
4. cloudformation: DeleteStack and poll DescribeStacks until DELETE_COMPLETE.
5. servicediscovery: GetNamespace(Id=<the namespace id>). Observe HTTP 200 with the namespace still fully described. Expected: HTTP 404 with Error.Code 'NamespaceNotFound' and an empty Error.Message.
6. Also then expect (currently unreached): ListNamespaces filtered NAME EQ <ns name> returns no namespaces, and route53 GetHostedZone(Id=<the namespace's HostedZoneId>) is refused NoSuchHostedZone with message 'No hosted zone found with ID: <zone id>'.
