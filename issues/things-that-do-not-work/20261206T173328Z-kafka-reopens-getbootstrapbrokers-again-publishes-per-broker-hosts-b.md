Issue-Severity: CRITICAL
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kafka.deploy-msk-cluster-cfn-active-and-bootstrap-brokers kafka.e2e-cluster-scram-auth-produce-consume-teardown kafka.e2e-cluster-topic-lifecycle-produce-consume-teardown kafka.kafka-native-codecs-headers-timestamps-partition-growth-transactions-and-seeks kafka.kafka-native-snappy-and-lz4-records-round-trip-and-a-topic-codec-recompresses-them kafka.kafka-produce-fetch-in-vpc kafka.msk-cluster-configuration-num-partitions-default-is-applied-by-the-broker kafka.msk-open-monitoring-jmx-exporter-serves-prometheus-and-the-disabled-node-exporter-refuses kafka.scram-secret-disassociation-immediate-auth-revocation kafka.topic-partition-key-hash-consistent-routing kafka.topic-partition-key-ordering-preserved kafka.topic-partition-message-order-preserved kafka.topic-partition-message-ordering-preserved kafka.topic-retention-config-echoed-over-scram-message-readable kafka.topic-retention-ms-config-echoed-with-broker-sweep-interval kafka.topic-retention-ms-expires-old-messages kafka.topic-retention-ttl-expiry-hides-old-messages
Issue-Shape-Id: com.amazonaws.kafka#Kafka
Issue-Key: kafka.deploy-msk-cluster-cfn-active-and-bootstrap-brokers|run#18|PublishedUrlRejected|socket.getaddrinfo(*ctx.endpoint_host(host, int(port))) # raises socket.gaierror if the hostname is not resolvable
Issue-Key: kafka.e2e-cluster-scram-auth-produce-consume-teardown|_grant_scram_acls#13|PublishedUrlRejected|brokers = ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.e2e-cluster-topic-lifecycle-produce-consume-teardown|_grant_scram_acls#15|PublishedUrlRejected|brokers = ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.kafka-native-codecs-headers-timestamps-partition-growth-transactions-and-seeks|_iam_brokers#11|PublishedUrlRejected|return ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.kafka-native-snappy-and-lz4-records-round-trip-and-a-topic-codec-recompresses-them|_iam_brokers#11|PublishedUrlRejected|return ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.kafka-produce-fetch-in-vpc|run#17|PublishedUrlRejected|broker_list = [ctx.endpoint_host(h, p) for h, p in broker_list]
Issue-Key: kafka.msk-cluster-configuration-num-partitions-default-is-applied-by-the-broker|<genexpr>#1|PublishedUrlRejected|return ",".join("%s:%d" % ctx.endpoint_host(h, port or int(p)) for h, p in pairs)
Issue-Key: kafka.msk-open-monitoring-jmx-exporter-serves-prometheus-and-the-disabled-node-exporter-refuses|<genexpr>#1|PublishedUrlRejected|return ",".join("%s:%d" % ctx.endpoint_host(h, port or int(p)) for h, p in pairs)
Issue-Key: kafka.scram-secret-disassociation-immediate-auth-revocation|_route#9|PublishedUrlRejected|return ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.topic-partition-key-hash-consistent-routing|_grant_scram_acls#3|PublishedUrlRejected|brokers = ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.topic-partition-key-ordering-preserved|_grant_scram_acls#14|PublishedUrlRejected|brokers = ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.topic-partition-message-order-preserved|_grant_scram_acls#3|PublishedUrlRejected|brokers = ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.topic-partition-message-ordering-preserved|_grant_scram_acls#6|PublishedUrlRejected|brokers = ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.topic-retention-config-echoed-over-scram-message-readable|_grant_scram_acls#7|PublishedUrlRejected|brokers = ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.topic-retention-ms-config-echoed-with-broker-sweep-interval|_route#19|PublishedUrlRejected|return ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.topic-retention-ms-expires-old-messages|_route#16|PublishedUrlRejected|return ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Key: kafka.topic-retention-ttl-expiry-hides-old-messages|_grant_scram_acls#7|PublishedUrlRejected|brokers = ["%s:%d" % ctx.endpoint_host(h, int(p)) for h, p in pairs]
Issue-Commit: 8b2f7ebb84f08826f350678fc74ceb455ec554d5

# REOPENS: GetBootstrapBrokers again publishes per-broker hosts (b-<n>.<cluster>.<id>.c<n>.kafka.<region>.localhost) the emulator does not serve, so 17 MSK native data-plane checks never connect (host_not_own)

> _Note: this issue was identified against the code base at commit `8b2f7ebb84f08826f350678fc74ceb455ec554d5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetBootstrapBrokers

## Description
REOPENS 20261204T041041Z-kafka-getbootstrapbrokers-publishes-per-broker-hosts-b-n-cluster.md: its fix left the call refused. The advertised bootstrap host is again refused by the harness with verdict host_not_own, in exactly the host form that issue described, so this is NOT a new defect — it is that refusal recurring after the issue was resolved. Also neighbouring and NOT covering it: fixed 20261205T062148Z-kafka-getbootstrapbrokers-advertises-ip-literal-broker-hosts-instead.md (its fix replaced loopback literals with per-broker DNS names again, which is the state observed now), fixed 20261128T060726Z-kafka-getbootstrapbrokers-advertises-raw-ip-literals-instead-of-per.md (same oscillation one cycle earlier) and open 20261126T200529Z-kafka-getbootstrapbrokers-advertises-one-distinct-broker-host-for-a.md (the distinct-host COUNT, a different cause: today the count is right and the ownership is wrong). The two constraints must be satisfied AT ONCE, and the oscillation between them is itself the thing to stop: N distinctly named broker endpoints that the emulator actually answers on.

ONE root cause.

Cause 1 of 1: every BootstrapBrokerString* member GetBootstrapBrokers publishes names a host the emulator is not reachable on.

AWS: Smithy (services/service-com-amazonaws-kafka-kafka/smithy-model/com-amazonaws-kafka-kafka.json) GetBootstrapBrokers = GET /v1/clusters/{ClusterArn}/bootstrap-brokers, success code 200; input ClusterArn (@httpLabel, @required); output BootstrapBrokerString (jsonName bootstrapBrokerString, target __string) plus the Tls / SaslScram / SaslIam / PublicTls / PublicSaslScram / PublicSaslIam / VpcConnectivityTls / VpcConnectivitySaslScram / VpcConnectivitySaslIam / *Ipv6 siblings; modeled errors BadRequestException 400, ConflictException 409, ForbiddenException 403, UnauthorizedException 401, InternalServerErrorException 500. The model types each member only as a string, so the string's CONTENT is recorded behavior only: on real MSK each member is a comma-separated host:port list, one entry per broker node, each host that broker's own endpoint name, all entries sharing the single port of that access method — and, the invariant that matters here, every advertised host:port is an address the responder actually accepts connections on, because reading that string and dialling it is the only documented way to reach the cluster's brokers.

Emulator: for a provisioned cluster that has reached ACTIVE, the published entries name hosts of the form b-<broker-index>.<cluster-name>.<hash>.c<n>.kafka.<region>.localhost:<port>. That host is not one of the emulator's own hosts, so when a client resolves the published address the publication is refused: simparity.published.PublishedUrlRejected — "endpoint_host was given <host>:<port> (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address". The fixed text of that refusal is the whole sentence after the published value; the host and port in it are per-run values of this environment and are NOT the requirement. There is no diverging HTTP status or error code to quote: the call is a 200 whose published address is unusable.

Why: a client that relies on AWS's behavior reads BootstrapBrokerString* and connects to it. Against this emulator that address does not resolve to the emulator, so every native-protocol workflow dies at connect, before a single assertion of its own contract is reached: SASL/SCRAM and SASL/IAM produce/consume, topic create/produce/consume/delete lifecycles, partition-key routing and per-partition ordering, retention/TTL expiry and retention config echo, snappy/lz4 codec round-trips and recompression, the broker-applied num.partitions default of a cluster Configuration, SCRAM secret disassociation revoking auth, the CloudFormation-deployed cluster's reachability check, and the per-broker open-monitoring exporter probes. The control plane answers 200 throughout, so the data plane looks present and is entirely unreachable.

Fix: the GetBootstrapBrokers handler in the kafka crate (services/service-com-amazonaws-kafka-kafka/src/ops/get_bootstrap_brokers.rs) together with the broker-plane endpoint/authority allocation in that crate's state layer that renders each bootstrapBrokerString* member — the component that chooses the host written into each entry. It must publish, per broker node, a distinct endpoint whose HOST is one the emulator is reachable on (its own endpoint host, a documented own host, or a loopback address for a loopback endpoint), with the access method's single port shared across entries. A cosmetic per-broker DNS name nothing resolves or listens on is not a publishable address; neither is one host repeated N times.

Traces: all 17 failing checks below fail on this identical PublishedUrlRejected refusal, each with its own per-run host/port — kafka.deploy-msk-cluster-cfn-active-and-bootstrap-brokers, kafka.e2e-cluster-scram-auth-produce-consume-teardown, kafka.e2e-cluster-topic-lifecycle-produce-consume-teardown, kafka.kafka-native-codecs-headers-timestamps-partition-growth-transactions-and-seeks, kafka.kafka-native-snappy-and-lz4-records-round-trip-and-a-topic-codec-recompresses-them, kafka.kafka-produce-fetch-in-vpc, kafka.msk-cluster-configuration-num-partitions-default-is-applied-by-the-broker, kafka.msk-open-monitoring-jmx-exporter-serves-prometheus-and-the-disabled-node-exporter-refuses, kafka.scram-secret-disassociation-immediate-auth-revocation, kafka.topic-partition-key-hash-consistent-routing, kafka.topic-partition-key-ordering-preserved, kafka.topic-partition-message-order-preserved, kafka.topic-partition-message-ordering-preserved, kafka.topic-retention-config-echoed-over-scram-message-readable, kafka.topic-retention-ms-config-echoed-with-broker-sweep-interval, kafka.topic-retention-ms-expires-old-messages, kafka.topic-retention-ttl-expiry-hides-old-messages.

## Evidence
Suite simparity-behavioral-aws-v1: 189/239 passed (79.1%), 47 mismatched, 3 errored, 0 skipped, 0 unloadable. Service heading `### kafka`: 186/229 (81%), 43 failed — 21 of them marked OWNED by an open issue and skipped.

Detail, verbatim (tail), identical in shape for all 17 checks — example from kafka.e2e-cluster-topic-lifecycle-produce-consume-teardown:
  File "context.py", line 772, in endpoint_host
    self._published_target(f"{published_host}:{port}", "endpoint_host")
  File "context.py", line 724, in _published_target
    raise PublishedUrlRejected(f"{message}: {problem[1]}", problem[0], value_class(value))
  simparity.published.PublishedUrlRejected: endpoint_host was given b-1.sim2real-msk-e2e-b126927f40e1.a63a39.c1.kafka.us-west-2.localhost:42889 (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address

The same refusal, with that check's own cluster name/hash/broker-index/port:
  deploy-msk-cluster-cfn-active-and-bootstrap-brokers -> b-1.sim2real-msk-cfn-e81296ea5052-cluster.bdb9ef.c5.kafka.us-west-2.localhost:45737
  e2e-cluster-scram-auth-produce-consume-teardown -> b-1.sim2real-msk-scram-e50e17e3f883.f83b00.c4.kafka.us-west-2.localhost:35505
  kafka-native-codecs-headers-timestamps-partition-growth-transactions-and-seeks -> b-1.sim2real-msk-native-892ddce01565.b1241b.c1.kafka.us-west-2.localhost:36251
  kafka-native-snappy-and-lz4-records-round-trip-... -> b-1.sim2real-msk-codec-e8063fa7b676.3f8262.c3.kafka.us-west-2.localhost:38105
  kafka-produce-fetch-in-vpc -> b-1.sim2real-behav-msk-invpc-2b7e9e970c4b.a56431.c2.kafka.us-west-2.localhost:46013
  msk-cluster-configuration-num-partitions-default-is-applied-by-the-broker -> b-1.sim2real-behav-kcfg-msk-c33616f221bc.cbc6cb.c7.kafka.us-west-2.localhost:40391
  msk-open-monitoring-jmx-exporter-... -> b-1.sim2real-behav-kmon-msk-ff6a0b02dd9b.4571d0.c6.kafka.us-west-2.localhost:37499
  scram-secret-disassociation-immediate-auth-revocation -> b-1.sim2real-revoke-a33344975fd5.657b31.c9.kafka.us-west-2.localhost:34387
  topic-partition-key-hash-consistent-routing -> b-1.sim2real-msk-keyhash-0765912fd0fb.1e2717.c5.kafka.us-west-2.localhost:39415
  topic-partition-key-ordering-preserved -> b-1.sim2real-order-ec2b7414d240.d0a3f9.c5.kafka.us-west-2.localhost:37493
  topic-partition-message-order-preserved -> b-1.sim2real-msk-order-5f8de7f9ffba.04ab27.c6.kafka.us-west-2.localhost:42647
  topic-partition-message-ordering-preserved -> b-1.sim2real-ord-6ccf9ea2237b.b625a5.c2.kafka.us-west-2.localhost:35019
  topic-retention-config-echoed-over-scram-message-readable -> b-1.sim2real-ttl-97d542458123.909bc5.c4.kafka.us-west-2.localhost:37411
  topic-retention-ms-config-echoed-with-broker-sweep-interval -> b-1.sim2real-kafka-ret-d4e6ad631e0b.b1afda.c7.kafka.us-west-2.localhost:39229
  topic-retention-ms-expires-old-messages -> b-1.sim2real-kafka-ret-fb0cc3d47839.02964d.c5.kafka.us-west-2.localhost:42435
  topic-retention-ttl-expiry-hides-old-messages -> b-1.sim2real-ttl-105285dbf289.91e4b7.c3.kafka.us-west-2.localhost:44939

Expected (AWS): GetBootstrapBrokers returns 200 with BootstrapBrokerString* listing one entry per broker node, each a per-broker endpoint the responder actually accepts connections on, all entries sharing that access method's single port, so the client that just read the string can dial it and speak the Kafka protocol.

Actual (emulator): 200 with per-broker entries whose host is b-<n>.<cluster-name>.<hash>.c<n>.kafka.<region>.localhost — not one of the emulator's own hosts. The publication is refused (PublishedUrlRejected, problem class host_not_own) and no native-protocol byte is ever exchanged.

Per-run values that are NOT requirements: every cluster name, hash segment, broker index and port above, the region and the .localhost suffix as literals, generated topic names, ARNs, VPC/subnet/security-group ids, request ids and timestamps.

Model evidence: services/service-com-amazonaws-kafka-kafka/smithy-model/com-amazonaws-kafka-kafka.json — GetBootstrapBrokers GET /v1/clusters/{ClusterArn}/bootstrap-brokers code 200; input ClusterArn @httpLabel @required; output BootstrapBrokerString jsonName bootstrapBrokerString target __string plus the Tls/SaslScram/SaslIam/Public*/VpcConnectivity*/*Ipv6 variants; errors BadRequestException 400, ConflictException 409, ForbiddenException 403, UnauthorizedException 401, InternalServerErrorException 500.

## Steps to Reproduce
1. Boot the emulator from this checkout with kafka mounted (plus ec2/kms/secretsmanager for the surrounding network and SCRAM setup); confirm the kafka service answers.
2. CreateCluster a provisioned cluster (e.g. InstanceType kafka.t3.small or kafka.m5.large, a current KafkaVersion, NumberOfBrokerNodes=2 across two client subnets in distinct AZs, EbsStorageInfo.VolumeSize 10) and poll DescribeClusterV2 until State=ACTIVE.
3. Call GetBootstrapBrokers on the ClusterArn and split the relevant BootstrapBrokerString* member on ','.
4. For each host:port entry, check the HOST against the hosts the emulator is reachable on (its endpoint host, a documented own host, or a loopback address). Observe the published host is b-<n>.<cluster-name>.<hash>.c<n>.kafka.<region>.localhost — not an own host — and the harness refuses the publication with PublishedUrlRejected '... its host is not one of the emulator's own hosts; a customer of the emulator needs an own host[:port]: the endpoint host, a documented own host or, for a loopback endpoint, a loopback address'.
5. Confirm the consequence: open a TCP connection to each advertised host:port and speak ApiVersions — nothing is reachable, so no produce/fetch can follow.
6. Satisfy BOTH constraints when fixing: N DISTINCT per-broker endpoints (one per broker node, see open issue 20261126T200529Z) whose hosts the emulator really answers on, sharing the access method's single port.
7. Re-replay exactly these 17 checks and confirm each gets past endpoint resolution and reaches its own data-plane assertions: kafka.deploy-msk-cluster-cfn-active-and-bootstrap-brokers, kafka.e2e-cluster-scram-auth-produce-consume-teardown, kafka.e2e-cluster-topic-lifecycle-produce-consume-teardown, kafka.kafka-native-codecs-headers-timestamps-partition-growth-transactions-and-seeks, kafka.kafka-native-snappy-and-lz4-records-round-trip-and-a-topic-codec-recompresses-them, kafka.kafka-produce-fetch-in-vpc, kafka.msk-cluster-configuration-num-partitions-default-is-applied-by-the-broker, kafka.msk-open-monitoring-jmx-exporter-serves-prometheus-and-the-disabled-node-exporter-refuses, kafka.scram-secret-disassociation-immediate-auth-revocation, kafka.topic-partition-key-hash-consistent-routing, kafka.topic-partition-key-ordering-preserved, kafka.topic-partition-message-order-preserved, kafka.topic-partition-message-ordering-preserved, kafka.topic-retention-config-echoed-over-scram-message-readable, kafka.topic-retention-ms-config-echoed-with-broker-sweep-interval, kafka.topic-retention-ms-expires-old-messages, kafka.topic-retention-ttl-expiry-hides-old-messages.
