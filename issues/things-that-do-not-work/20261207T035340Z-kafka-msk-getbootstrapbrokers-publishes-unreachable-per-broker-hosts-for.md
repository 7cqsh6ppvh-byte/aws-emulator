Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka.deploy-cfn-msk-cluster-active-and-reachable
Issue-Shape-Id: com.amazonaws.kafka#Kafka
Issue-Key: kafka.deploy-cfn-msk-cluster-active-and-reachable|run#16|PublishedUrlRejected|socket.gethostbyname(ctx.endpoint_host(host, 9092)[0])
Issue-Commit: 8c893f6ff97e340ef9163342cb96905ba2450da8

# MSK GetBootstrapBrokers publishes unreachable per-broker hosts for a CloudFormation-deployed AWS::MSK::Cluster, so the CFN reachability check never resolves a broker

> _Note: this issue was identified against the code base at commit `8c893f6ff97e340ef9163342cb96905ba2450da8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetBootstrapBrokers

## Description
REOPENS 20261204T041041Z-kafka-getbootstrapbrokers-publishes-per-broker-hosts-b-n-cluster.md: its fix left the call refused. The advertised bootstrap host is again an address the emulator does not answer on, in exactly the host form that issue described, so this is NOT a new defect — it is that refusal recurring after the issue was resolved. Neighbouring open issue 20261206T173328Z-kafka-reopens-getbootstrapbrokers-again-publishes-per-broker-hosts-b.md describes the same root cause but does NOT cover this check: its Issue-Trace-Ids / Issue-Key list names kafka.deploy-msk-cluster-cfn-active-and-bootstrap-brokers and 16 native data-plane checks, and does not carry the replay key of kafka.deploy-cfn-msk-cluster-active-and-reachable, which the suite reports as unowned. Open issue 20261126T200529Z-kafka-getbootstrapbrokers-advertises-one-distinct-broker-host-for-a.md covers the distinct-host COUNT, a different cause (here the count is right, the ownership of the hosts is wrong).

ONE root cause.

Cause 1 of 1: the per-broker hosts GetBootstrapBrokers publishes for a cluster created through CloudFormation's AWS::MSK::Cluster name addresses the emulator is not reachable on, so a client that reads the broker string cannot dial it.

AWS: Smithy (services/service-com-amazonaws-kafka-kafka/smithy-model/com-amazonaws-kafka-kafka.json) GetBootstrapBrokers = GET /v1/clusters/{ClusterArn}/bootstrap-brokers, success code 200; input ClusterArn (@httpLabel, @required); output BootstrapBrokerString (jsonName bootstrapBrokerString, target __string) plus the Tls / SaslScram / SaslIam / Public* / VpcConnectivity* / *Ipv6 siblings; modeled errors BadRequestException 400, ConflictException 409, ForbiddenException 403, UnauthorizedException 401, InternalServerErrorException 500. The model types each member only as a string, so the string's CONTENT is recorded behavior only: on real MSK each member is a comma-separated host:port list with one entry per broker node, each host that broker's own endpoint name, all entries sharing the single port of that access method — and, the invariant that matters here, every advertised host:port is an address the responder actually accepts connections on and whose host resolves, because reading that string and dialling it is the only documented way to reach a cluster's brokers. A cluster the CloudFormation stack reports CREATE_COMPLETE for is a cluster whose networking is really stood up.

Emulator: the stack reaches CREATE_COMPLETE, DescribeClusterV2 reports State=ACTIVE, and GetBootstrapBrokers answers 200 with the modelled number of entries — but each entry's host has the form b-<broker-index>.<cluster-name>.<hash>.c<n>.kafka.<region>.localhost:<port>, which is not one of the emulator's own hosts. Resolving the published address is therefore refused: simparity.published.PublishedUrlRejected — "endpoint_host was given <host>:<port> (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address". The fixed text of that refusal is the whole sentence after the published value; the host, cluster name, hash, broker index, port, region and the .localhost suffix in it are per-run values of this environment and are NOT part of the requirement. There is no diverging HTTP status or error code to quote: the call is a 200 whose published address is unusable.

Why: a client that deploys an MSK cluster with AWS::MSK::Cluster and then reads BootstrapBrokerString* to connect gets an address it cannot resolve or dial. The control plane claims success at every step (stack CREATE_COMPLETE, State=ACTIVE, 200 with two broker entries), so the cluster looks fully provisioned while its data plane is unreachable; any deploy-then-produce/consume pipeline fails at connect, after the deployment has been declared healthy.

Fix: the GetBootstrapBrokers handler in the kafka crate (services/service-com-amazonaws-kafka-kafka/src/ops/get_bootstrap_brokers.rs) together with the broker-plane endpoint/authority allocation in that crate's state layer that renders each bootstrapBrokerString* member, including the path that provisions a cluster created via the CloudFormation AWS::MSK::Cluster resource. It must publish, per broker node, a distinct endpoint whose HOST is one the emulator is reachable on (its own endpoint host, a documented own host, or a loopback address for a loopback endpoint), with the access method's single port shared across entries; a cosmetic per-broker DNS name nothing resolves or listens on is not a publishable address.

Traces: kafka.deploy-cfn-msk-cluster-active-and-reachable (the unowned failing check this issue is grounded in).

## Evidence
Suite simparity-behavioral-aws-v1: 192/239 passed (80.3%), 44 mismatched, 3 errored, 0 skipped, 0 unloadable. Service heading `### kafka`: 188/229 (82%), 41 failed — 40 of them marked OWNED by an open issue and skipped; this one is the only unowned kafka failure.

Failing check: [mismatch] kafka.deploy-cfn-msk-cluster-active-and-reachable. Detail, verbatim (tail):
  File "context.py", line 772, in endpoint_host
    self._published_target(f"{published_host}:{port}", "endpoint_host")
  File "context.py", line 724, in _published_target
    raise PublishedUrlRejected(f"{message}: {problem[1]}", problem[0], value_class(value))
  simparity.published.PublishedUrlRejected: endpoint_host was given b-1.sim2real-msk-029a499b22c0.7ef080.c2.kafka.us-west-2.localhost:9092 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address

Expected (AWS): after the AWS::MSK::Cluster stack reaches CREATE_COMPLETE and DescribeClusterV2 reports State=ACTIVE, GetBootstrapBrokers returns 200 with BootstrapBrokerString (or BootstrapBrokerStringTls) listing one entry per broker node (NumberOfBrokerNodes=2 -> 2 entries), each host resolvable and accepting connections on the shared port of that access method, so the client can dial it and speak the Kafka protocol.

Actual (emulator): 200 with two entries whose host is b-<n>.<cluster-name>.<hash>.c<n>.kafka.<region>.localhost — not one of the emulator's own hosts. The publication is refused (PublishedUrlRejected, problem class host_not_own) before DNS resolution is even attempted, and no broker byte is exchanged.

Per-run values that are NOT requirements: the cluster name sim2real-msk-029a499b22c0, the hash segment 7ef080, the broker index, the c2 suffix, the port 9092, the region us-west-2 and the .localhost suffix as literals, plus generated stack names, ARNs, VPC/subnet/security-group ids, request ids and timestamps.

Model evidence: services/service-com-amazonaws-kafka-kafka/smithy-model/com-amazonaws-kafka-kafka.json — GetBootstrapBrokers GET /v1/clusters/{ClusterArn}/bootstrap-brokers code 200; input ClusterArn @httpLabel @required; output BootstrapBrokerString jsonName bootstrapBrokerString target __string plus the Tls/SaslScram/SaslIam/Public*/VpcConnectivity*/*Ipv6 variants; errors BadRequestException 400, ConflictException 409, ForbiddenException 403, UnauthorizedException 401, InternalServerErrorException 500.

## Steps to Reproduce
1. Boot the emulator from this checkout with kafka, cloudformation and ec2 mounted; confirm all three answer.
2. Pick the highest ACTIVE version from ListKafkaVersions and CreateStack a template containing a single AWS::MSK::Cluster with ClusterName, that KafkaVersion, NumberOfBrokerNodes=2, BrokerNodeGroupInfo.InstanceType kafka.m5.large, ClientSubnets = two subnets in distinct AZs of the shared VPC, SecurityGroups = that VPC's default group, and an Output whose Value is !Ref MskCluster.
3. Wait for the stack to reach CREATE_COMPLETE and read the ClusterArn output.
4. Call DescribeClusterV2 on that ARN and confirm State=ACTIVE.
5. Call GetBootstrapBrokers on that ARN and split BootstrapBrokerString (or BootstrapBrokerStringTls) on ','. Observe 2 entries whose hosts are b-<n>.<cluster-name>.<hash>.c<n>.kafka.<region>.localhost.
6. Check each entry's HOST against the hosts the emulator is reachable on (its endpoint host, a documented own host, or a loopback address): it is none of them, and the harness refuses the publication with PublishedUrlRejected '... its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address'.
7. Confirm the consequence: resolve each advertised host and open a TCP connection to host:port — nothing resolves or listens, so no ApiVersions exchange is possible.
8. When fixing, satisfy both constraints at once: 2 DISTINCT per-broker endpoints (one per broker node) whose hosts the emulator really answers on, sharing the access method's single port.
9. Re-replay kafka.deploy-cfn-msk-cluster-active-and-reachable and confirm it gets past endpoint resolution and completes its DNS-resolvability assertion.
