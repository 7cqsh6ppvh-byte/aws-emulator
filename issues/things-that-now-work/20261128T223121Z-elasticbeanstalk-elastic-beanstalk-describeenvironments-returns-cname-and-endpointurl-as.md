Issue-Source: trace-sweep-divergence
Issue-Trace: elasticbeanstalk-python-environment-runs-uploaded-version
Issue-Step: task#24
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticbeanstalk-python-environment-runs-uploaded-version
Issue-Shape-Id: com.amazonaws.elasticbeanstalk#AWSElasticBeanstalkService
Issue-Key: elasticbeanstalk|DescribeEnvironments|2xx->2xx|$.DescribeEnvironmentsResponse.DescribeEnvironmentsResult.Environments.member.EndpointURL
Issue-Related: 20261126T073353Z-elasticbeanstalk-elastic-beanstalk-describeenvironments-publishes-a-cname-on-an.md
Issue-Commit: 40a18db47a25beb156e41a3a88717412175f8ec1

# Elastic Beanstalk DescribeEnvironments returns CNAME and EndpointURL as an emulator host:port/path URL instead of a DNS name

> _Note: this issue was identified against the code base at commit `40a18db47a25beb156e41a3a88717412175f8ec1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeEnvironments

## Description
This issue carries 1 cause.

Cause 1 of 1: DescribeEnvironments publishes an environment's CNAME and EndpointURL as an emulator host:port/path URL rather than as a DNS name. Fixture elasticbeanstalk-python-environment-runs-uploaded-version, steps task#24 and task#25.
AWS: Smithy: DescribeEnvironments output Environments -> EnvironmentDescriptionsList of EnvironmentDescription. EnvironmentDescription.CNAME targets DNSCname with @length min 1 max 255 and is documented as 'The URL to the CNAME for this environment'; EnvironmentDescription.EndpointURL is documented as 'For load-balanced, autoscaling environments, the URL to the LoadBalancer. For single-instance environments, the IP address of the instance.' Both are therefore host identities, not URLs with a port and a path. The recording shows AWS returning a CNAME that is a DNS hostname assembled from the requested CNAME prefix, the environment's generated sub-domain label, the region and the elasticbeanstalk.com suffix — i.e. of the shape <cname-prefix>.<generated-label>.<region>.elasticbeanstalk.com — and an EndpointURL that is a bare host/address (the fixture asserts EndpointURL's shape rather than its value, since the concrete load-balancer name is per-run).
Emulator: for a Ready environment the emulator returns CNAME as '<host>:<port>/_aws/elasticbeanstalk/<region>/<cname-prefix>-<id-suffix>' and EndpointURL as '<host>:<port>/_aws/elasticbeanstalk/<region>/_environment/<environment-id>' — a host:port pair plus an internal routing path. Neither value is a DNS name: it has a port, it has path segments, and the host part is the emulator's own listener address rather than a name under the environment's domain. Status is 200 on both sides; only these two members diverge. (The concrete host, port and generated ids differ per run and are not the requirement; the requirement is the SHAPE — CNAME must be a dotted DNS hostname ending in the regional elasticbeanstalk.com domain with no port and no path, and EndpointURL must be a bare host or IP address with no port and no path.)
Why: these two fields are what a client uses to reach the deployed application. Anything that treats CNAME as a DNS name — a Route 53 alias/CNAME record pointing at the environment, a certificate's SAN, an HTTP client doing 'GET http://<CNAME>/', or a health probe — fails, because a port and a path cannot appear in a DNS name; a client that builds a URL as 'http://' + EndpointURL produces a double-port/double-path URL. Deployment tooling that polls the published endpoint to decide a deploy succeeded therefore never confirms the environment is serving.
Fix: the environment-endpoint publication in the DescribeEnvironments handler and the environment state that backs it — the emulator must store and return a DNS-shaped CNAME for the environment (prefix + generated label + region + elasticbeanstalk.com) and a bare host/address EndpointURL, and keep any internal host:port/path routing detail out of these wire members.
Traces: elasticbeanstalk-python-environment-runs-uploaded-version#task#24 (representative), elasticbeanstalk-python-environment-runs-uploaded-version#task#25.

No open issue owns this replay key (the replay reports owned_by: [] for this cluster). The related open issues 20261124T063442Z-elasticbeanstalk-elastic-beanstalk-environment-cname-is-published-as-host.md, 20261126T073353Z-elasticbeanstalk-elastic-beanstalk-describeenvironments-publishes-a-cname-on-an.md and 20261107T192913Z-elasticbeanstalk-elastic-beanstalk-environments-have-no-data-plane-endpointurl.md describe adjacent CNAME/EndpointURL problems but none of them carries this fixture step, so this divergence is not re-replayed by any of them.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up: true, score 93.0%).

Fixture elasticbeanstalk-python-environment-runs-uploaded-version, step task#24 (cluster also covers task#25), operation DescribeEnvironments, verdict mismatch, expected_status 200, actual_status 200:
  $.DescribeEnvironmentsResponse.DescribeEnvironmentsResult.Environments.member.EndpointURL: value_mismatch — expected '<shaped-not-asserted>' (a bare load-balancer host / instance address), got '127.0.0.1:38527/_aws/elasticbeanstalk/us-west-2/_environment/e-0ac796e64d'
  $.DescribeEnvironmentsResponse.DescribeEnvironmentsResult.Environments.member.CNAME: value_mismatch — expected a DNS hostname of the shape <cname-prefix>.<generated-label>.<region>.elasticbeanstalk.com (recorded as 'sim2real-probe-eb-7eb34dd3.eba-m2wv44gs.us-west-2.elasticbeanstalk.com'), got '127.0.0.1:38527/_aws/elasticbeanstalk/us-west-2/sim2real-probe-eb-7eb34dd3-0ac796e64d'

The host 127.0.0.1, the port 38527, the label 'eba-m2wv44gs' and the id 'e-0ac796e64d' are per-run values and are not the requirement; the requirement is that CNAME is a dotted DNS name under the regional elasticbeanstalk.com domain with no port and no path, and that EndpointURL is a bare host or IP address with no port and no path.

Model evidence (services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/smithy-model/com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice.json): DescribeEnvironments output Environments -> EnvironmentDescriptionsList; EnvironmentDescription.CNAME -> DNSCname @length {min 1, max 255} ('The URL to the CNAME for this environment'); EnvironmentDescription.EndpointURL ('For load-balanced, autoscaling environments, the URL to the LoadBalancer. For single-instance environments, the IP address of the instance.').

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout.
2. Replay the wire fixture corpus (trace set simparity-wire-aws-v1).
3. Replay fixture elasticbeanstalk-python-environment-runs-uploaded-version and stop at step task#24: it creates an application, uploads and creates an application version, creates a Python environment with a CNAME prefix, waits for Ready, then calls DescribeEnvironments.
4. Read Environments.member.CNAME and Environments.member.EndpointURL from the 200 response. CNAME comes back as '<host>:<port>/_aws/elasticbeanstalk/<region>/<prefix>-<id>' and EndpointURL as '<host>:<port>/_aws/elasticbeanstalk/<region>/_environment/<env-id>' — both contain a port and path segments, so neither is a DNS name or a bare address as AWS returns.
5. Step task#25 of the same fixture shows the identical divergence.
