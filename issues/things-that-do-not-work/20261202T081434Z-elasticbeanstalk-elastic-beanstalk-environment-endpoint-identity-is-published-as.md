Issue-Source: trace-sweep-divergence
Issue-Trace: elasticbeanstalk-python-environment-runs-uploaded-version
Issue-Step: task#24
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticbeanstalk-python-environment-runs-uploaded-version
Issue-Shape-Id: com.amazonaws.elasticbeanstalk#AWSElasticBeanstalkService
Issue-Key: elasticbeanstalk|DescribeEnvironments|2xx->2xx|$.DescribeEnvironmentsResponse.DescribeEnvironmentsResult.Environments.member.CNAME
Issue-Related: 20261128T223121Z-elasticbeanstalk-elastic-beanstalk-describeenvironments-returns-cname-and-endpointurl-as.md
Issue-Commit: 6d74e2e0ee9148769d87d142a623ee0ae7bac690

# Elastic Beanstalk environment endpoint identity is published as an emulator host:port/path URL instead of a DNS name

> _Note: this issue was identified against the code base at commit `6d74e2e0ee9148769d87d142a623ee0ae7bac690`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeEnvironments

## Description
This issue carries 1 cause.

Cause 1 of 1: DescribeEnvironments publishes an environment's CNAME and EndpointURL as an emulator host:port/path URL rather than as a host identity. Fixture elasticbeanstalk-python-environment-runs-uploaded-version, step task#24 (cluster also covers task#25).

AWS: Smithy (services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/smithy-model/com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice.json): DescribeEnvironments output member Environments -> EnvironmentDescriptionsList of EnvironmentDescription. EnvironmentDescription.CNAME targets DNSCname and is documented 'The URL to the CNAME for this environment'; EnvironmentDescription.EndpointURL is documented 'For load-balanced, autoscaling environments, the URL to the LoadBalancer. For single-instance environments, the IP address of the instance.' Both members are therefore host identities. The recording shows AWS returning CNAME as a dotted DNS hostname assembled from the CNAME prefix the caller requested, the environment's generated sub-domain label, the region and the elasticbeanstalk.com suffix - i.e. of the shape <cname-prefix>.<generated-label>.<region>.elasticbeanstalk.com - with no scheme, no port and no path segments; EndpointURL is asserted by shape rather than by value in the fixture ('<shaped-not-asserted>'), because the concrete load-balancer name is per-run, and the shape it must satisfy is a bare host name or IP address, again with no port and no path.

Emulator: for the same Ready environment the emulator returns both members as its own listener address followed by an internal routing path - CNAME as '<host>:<port>/_aws/elasticbeanstalk/<region>/<cname-prefix>' and EndpointURL as '<host>:<port>/_aws/elasticbeanstalk/<region>/_environment/<environment-id>'. Status is 200 on both sides and no other member of the response diverges; only these two values do. The concrete host, the concrete port, the generated sub-domain label and the generated environment id all differ per run and are NOT the requirement. The requirement is the shape: CNAME must be a dotted DNS name under the regional elasticbeanstalk.com domain carrying no port and no path, and EndpointURL must be a bare host or IP address carrying no port and no path. The emulator's values fail that shape structurally, not just by differing in host or port: a colon-port and '/'-separated path segments can never appear in a DNS name.

Why: CNAME and EndpointURL are the two fields a client uses to reach the deployed application. Anything that consumes CNAME as a DNS name breaks - a Route 53 alias or CNAME record pointed at the environment, a certificate subject-alternative-name, an HTTP client issuing 'GET http://<CNAME>/', or a health probe - because the value is not resolvable and contains characters a hostname cannot contain. A client that builds a URL as 'http://' + EndpointURL produces a URL with a duplicated port and path. Deployment tooling that polls the published endpoint to decide whether a deploy succeeded therefore never confirms the environment is serving, even though the environment reports Ready.

Fix: the environment-endpoint publication in the DescribeEnvironments handler and the environment state that backs it. The emulator must store and serialize a DNS-shaped CNAME for the environment (requested prefix + generated label + region + elasticbeanstalk.com) and a bare host/address EndpointURL, keeping any internal host:port/path routing detail out of these two wire members.

Traces: elasticbeanstalk-python-environment-runs-uploaded-version#task#24 (representative), elasticbeanstalk-python-environment-runs-uploaded-version#task#25.

Ownership note: the replay reports owned_by: [] for this cluster, so no open issue carries its replay key. The open issues 20261128T223121Z-elasticbeanstalk-elastic-beanstalk-describeenvironments-returns-cname-and-endpointurl-as.md, 20261124T063442Z-elasticbeanstalk-elastic-beanstalk-environment-cname-is-published-as-host.md and 20261107T192913Z-elasticbeanstalk-elastic-beanstalk-environments-have-no-data-plane-endpointurl.md describe the same or adjacent CNAME/EndpointURL faults; the first of those names the same fixture and step but its Issue-Key covers only the EndpointURL member, so the replay does not treat it as owning this CNAME+EndpointURL cluster. A fixer should check whether a single change closes all of them.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true, score_pct 96.2, steps_total 157, steps_passed 151, steps_mismatched 6, divergence_count 4.

Fixture elasticbeanstalk-python-environment-runs-uploaded-version, step task#24 (affected_count 2; cluster also covers task#25), service elasticbeanstalk, operation DescribeEnvironments, verdict mismatch, expected_status 200, actual_status 200:

  $.DescribeEnvironmentsResponse.DescribeEnvironmentsResult.Environments.member.EndpointURL: value_mismatch - expected '<shaped-not-asserted>' (a bare load-balancer host name or instance IP address), got '127.0.0.1:36779/_aws/elasticbeanstalk/us-west-2/_environment/e-17bc2c606c'

  $.DescribeEnvironmentsResponse.DescribeEnvironmentsResult.Environments.member.CNAME: value_mismatch - expected a dotted DNS hostname of the shape <cname-prefix>.<generated-label>.<region>.elasticbeanstalk.com (recorded as 'sim2real-probe-eb-79d47c06.eba-m2wv44gs.us-west-2.elasticbeanstalk.com'), got '127.0.0.1:36779/_aws/elasticbeanstalk/us-west-2/sim2real-probe-eb-79d47c06'

Fixed vs variable parts of the expected values: the fixed part of CNAME is the trailing '.<region>.elasticbeanstalk.com' domain and the dotted-label form itself; the variable parts are the CNAME prefix (taken from the CreateEnvironment request) and the generated sub-domain label. The host 127.0.0.1, the port 36779, the label 'eba-m2wv44gs' and the environment id 'e-17bc2c606c' are per-run values and are not themselves the requirement.

Model evidence: EnvironmentDescription.CNAME -> DNSCname, documentation 'The URL to the CNAME for this environment.'; EnvironmentDescription.EndpointURL, documentation 'For load-balanced, autoscaling environments, the URL to the LoadBalancer. For single-instance environments, the IP address of the instance.'

## Steps to Reproduce
1. git_clone the repository and boot the emulator built from that checkout.
2. Replay the wire fixture corpus for trace set simparity-wire-aws-v1.
3. Replay fixture elasticbeanstalk-python-environment-runs-uploaded-version and stop at step task#24: it creates an application, uploads and creates an application version, creates a Python environment with a CNAME prefix, waits for the environment to become Ready, then calls DescribeEnvironments.
4. Read Environments.member.CNAME and Environments.member.EndpointURL out of the 200 response. CNAME comes back as '<host>:<port>/_aws/elasticbeanstalk/<region>/<cname-prefix>' and EndpointURL as '<host>:<port>/_aws/elasticbeanstalk/<region>/_environment/<env-id>'; both carry a port and path segments, so neither is a DNS name or a bare address as AWS returns.
5. Step task#25 of the same fixture repeats the identical divergence.
6. Confirm the shape requirement independently of per-run values: assert that CNAME contains no ':' and no '/' and ends in '.<region>.elasticbeanstalk.com', and that EndpointURL contains no ':' and no '/'.
