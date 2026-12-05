Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticbeanstalk__logs.eb-stream-logs-delivers-the-application-stdout-to-the-derived-log-group
Issue-Key: elasticbeanstalk__logs.eb-stream-logs-delivers-the-application-stdout-to-the-derived-log-group|_routed_request#20|PublishedUrlRejected|target, route = ctx.endpoint_route(url)
Issue-Commit: b3326ba07600c47da02c2b0eb4e13ae8bc1a3d19

# elasticbeanstalk__logs: an environment's published CNAME is an AWS-shaped elasticbeanstalk.com host the emulator does not serve, so nothing can reach the deployed application

> _Note: this issue was identified against the code base at commit `b3326ba07600c47da02c2b0eb4e13ae8bc1a3d19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeEnvironments

## Description
One net-new root cause, grounded in the single failing check the suite report lists under `### elasticbeanstalk__logs` (0/1, 1 failed) and marks neither "ALREADY FILED" nor "OWNED by" any open issue. This one is NOT a budget timeout: the emulator published a concrete value and the harness refused it, so the divergence is fully attributable.

PRIOR WORK (none covers this failure; the check is marked neither OWNED nor ALREADY FILED): 20261109T143515Z-elasticbeanstalk-logs-an-elastic-beanstalk-environment-s-cname-is-published.md (RESOLVED) recorded a CNAME published as <name>.<region>.elasticbeanstalk.com, an address the emulator does not serve — the same class of defect, now re-appearing with the <prefix>.eba-<token>.<region>.elasticbeanstalk.com spelling. Also resolved: 20261126T073353Z (CNAME on an unserved .elasticbeanstalk.localhost host) and 20261128T223121Z / 20261125T073514Z (CNAME/EndpointURL published as an emulator host:port/path string instead of a DNS name). Those two resolved families pull in opposite directions, and the requirement is BOTH: an AWS-shaped DNS name that the emulator also serves. Related OPEN issues that do NOT carry this check's replay key, named so one fix can be shared: 20261107T192913Z-elasticbeanstalk-elastic-beanstalk-environments-have-no-data-plane-endpointurl.md, 20261202T081434Z-elasticbeanstalk-elastic-beanstalk-environment-endpoint-identity-is-published-as.md and 20261124T063442Z-elasticbeanstalk-elastic-beanstalk-environment-cname-is-published-as-host.md.

Cause 1 of 1: the environment endpoint identity Elastic Beanstalk publishes names a host that is not one of the emulator's own hosts and that the emulator serves nothing on, so a client that follows the published CNAME/EndpointURL — as every Beanstalk data-plane workflow must — cannot reach the deployed application at all, and the StreamLogs-to-CloudWatch-Logs scenario built on top of it (drive the app over HTTP, then assert its stdout line reaches the derived log group) can never start.
Failing check ids for this cause: elasticbeanstalk__logs.eb-stream-logs-delivers-the-application-stdout-to-the-derived-log-group.

AWS: Smithy (elasticbeanstalk) EnvironmentDescription.CNAME targets DNSCname (@length 1..255) and is documented as 'The URL to the CNAME for this environment'; EnvironmentDescription.EndpointURL is documented as 'For load-balanced, autoscaling environments, the URL to the LoadBalancer. For single-instance environments, the IP address of the instance.'; Status is the EnvironmentStatus enum (Launching, Updating, Ready, Terminating, Terminated, Aborting, LinkingFrom, LinkingTo). The reachability itself is recorded behavior only (the model states no transport requirement): for a Ready environment, an HTTP GET against the published CNAME reaches the running application and returns its response — on AWS the CNAME has the shape <cname-prefix>.<token>.<region>.elasticbeanstalk.com, where '.elasticbeanstalk.com' and the region are fixed text and the prefix and token come from the request and from Beanstalk's own allocation. Against an emulator the same contract holds with the emulator standing in for AWS: the published host must be one the emulator answers on, so that a client resolving and calling it reaches the environment's application.

Emulator: the check's very first data-plane step is refused by the harness when it tries to route the published endpoint — `simparity.published.PublishedUrlRejected: endpoint_url was given http://<env-name>.eba-<token>.us-west-2.elasticbeanstalk.com/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:<port>/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener`. In that message the fixed text is the rejection sentence; the environment name, the eba- token and the port are per-run values. So the emulator announced an address other than the one it is reached on: the CNAME carries AWS's DNS shape but the emulator neither serves that host nor registers a per-resource listener for it.

Why: a client relying on AWS's behavior reads CNAME/EndpointURL and calls it — that is the only published way to reach a Beanstalk application. Against the emulator every such call leaves the emulator entirely (or fails to resolve), so deploying an application and then exercising it is impossible: health checks, smoke tests after a deployment, SwapEnvironmentCNAMEs traffic moves, and any log/metric assertion that first has to drive the app over HTTP (as this check does, via /sim2real/log) all break, and they break in a way that looks like a network problem rather than a missing data plane.

Fix: the elasticbeanstalk environment endpoint publication and the listener registration behind it — the CNAME and EndpointURL members that CreateEnvironment/DescribeEnvironments serve must name a host the emulator actually answers on (its own host:port, or an AWS-shaped elasticbeanstalk.com hostname registered as a per-resource listener/own host so it can be routed), and that endpoint must be served by the environment's running application for a Ready environment. The AWS-shaped DNS spelling and reachability are both requirements: publishing one without the other is what the resolved issues above kept alternating between.

Traces: elasticbeanstalk__logs.eb-stream-logs-delivers-the-application-stdout-to-the-derived-log-group (PublishedUrlRejected on the published environment endpoint).

## Evidence
Suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 1156/1450 passed (79.7%), 229 mismatched, 65 errored, 0 skipped, bootstrap_signal false. Service heading '### elasticbeanstalk__logs': 0/1 (0%), 1 failed; the report marks that check neither OWNED nor ALREADY FILED.

Failing check, verbatim from the report:
[mismatch] elasticbeanstalk__logs.eb-stream-logs-delivers-the-application-stdout-to-the-derived-log-group
Error: File "context.py", line 708, in endpoint_route
    return self._published_target(url, "endpoint_url"), {}
  File "context.py", line 724, in _published_target
    raise PublishedUrlRejected(f"{message}: {problem[1]}", problem[0], value_class(value))
simparity.published.PublishedUrlRejected: endpoint_url was given http://sim2real-eb-log-env-6d7714910ef2.eba-vnklxalv.us-west-2.elasticbeanstalk.com/ (published by the emulator or built by the check): its host is not one of the emulator's own hosts; a customer of the emulator needs http(s)://127.0.0.1:36751/<resource path>, or http(s)://<own host>:<port>/<path> on a per-resource listener

Expected (AWS): a Ready environment's EnvironmentDescription.CNAME is a DNS name of the form <cname-prefix>.<token>.<region>.elasticbeanstalk.com and an HTTP GET to 'http://<CNAME>/' reaches the deployed application and returns its response (here the stdlib app's nonce body, and 'http://<CNAME>/sim2real/log' makes the app write 'SIM2REAL-LOG-LINE <nonce>' to its stdout, which StreamLogs then delivers to the derived CloudWatch Logs group). EndpointURL likewise names the load balancer (or the single instance) and is reachable.

Actual (emulator): the published CNAME is an AWS-shaped elasticbeanstalk.com host that the emulator does not serve and has not registered as one of its own hosts, so the published endpoint cannot be routed to the emulator at all and the check is refused before any application request is made. No Beanstalk API error code is involved — the operations answered; the defect is the value they published.

Per-run values, not requirements: the environment name, the 'eba-vnklxalv' token, the region in the host, the emulator's 127.0.0.1 port (36751 in this run) and the application nonce. The requirement is that the published host be one the emulator answers on and that a GET to the published CNAME reach the environment's application.

Smithy consulted (elasticbeanstalk): EnvironmentDescription members CNAME (target DNSCname, @length 1..255, 'The URL to the CNAME for this environment'), EndpointURL ('For load-balanced, autoscaling environments, the URL to the LoadBalancer. For single-instance environments, the IP address of the instance.'), Status (EnvironmentStatus enum: Aborting, Launching, LinkingFrom, LinkingTo, Updating, Ready, Terminating, Terminated), EnvironmentArn, Health, HealthStatus, Resources, Tier. The reachability of the published endpoint is recorded behavior only.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay elasticbeanstalk__logs.eb-stream-logs-delivers-the-application-stdout-to-the-derived-log-group; it reproduces as the PublishedUrlRejected above.
2. elasticbeanstalk CreateApplication, CreateStorageLocation, upload a source bundle for a stdlib HTTP application that serves a nonce on '/' and writes 'SIM2REAL-LOG-LINE <nonce>' to stdout on '/sim2real/log', then CreateApplicationVersion(Process=true) and wait for the version to be PROCESSED.
3. CreateEnvironment with that version and a web-tier solution stack; poll DescribeEnvironments until Status is 'Ready' and read CNAME and EndpointURL.
   -> AWS: CNAME is <cname-prefix>.<token>.<region>.elasticbeanstalk.com.
   -> Emulator: it publishes http://<env-name>.eba-<token>.<region>.elasticbeanstalk.com/ — AWS-shaped, but not a host the emulator serves.
4. Try to reach 'http://<CNAME>/' as a customer of the emulator would (resolve the published host and GET it, or route it through the harness's endpoint_route).
   -> AWS: HTTP 200 with the application's nonce body.
   -> Emulator: the published host is not one of the emulator's own hosts, so the request cannot be routed to the emulator at all; the harness raises PublishedUrlRejected naming it.
5. GET 'http://<CNAME>/sim2real/log' to make the application write its stdout line, then (with StreamLogs enabled) poll the derived CloudWatch Logs group for that line.
   -> AWS: the line is delivered.
   -> Emulator: unreachable, so this step never runs.
6. Fix check: after the change, DescribeEnvironments must publish a CNAME/EndpointURL the emulator answers on, and a GET to that published value must return the deployed application's response. Re-replay the check id in trace_ids to confirm.
