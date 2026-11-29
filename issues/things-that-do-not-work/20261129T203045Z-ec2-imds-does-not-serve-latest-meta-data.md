Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.spotint-spot-request-fulfilment-boots-a-guest-that-reports-no-interruption-notice
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.spotint-spot-request-fulfilment-boots-a-guest-that-reports-no-interruption-notice|_assert_no_notice#31|AssertionError|assert _marker(out, "GUEST-LIFECYCLE-STATUS") == _HTTP_OK, (
Issue-Commit: 8565bd0ec89e2366fe173af47a88d7e42266b5ba

# ec2: IMDS does not serve /latest/meta-data/instance-life-cycle — a Spot instance's guest gets 404 instead of 200 "spot"

> _Note: this issue was identified against the code base at commit `8565bd0ec89e2366fe173af47a88d7e42266b5ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RequestSpotInstances

## Description
Cause 1 of 1: the instance metadata service the emulator serves to a guest has no `instance-life-cycle` category, so an instance cannot learn whether it was purchased as Spot or On-Demand.

AWS: the EC2 instance metadata service exposes the category `/latest/meta-data/instance-life-cycle` on every instance. A GET with a valid IMDSv2 token answers HTTP 200 with a bare body that is the purchase option of the instance — `spot` for an instance launched from a Spot request, `on-demand` otherwise — with no trailing structure. (Recorded behavior only: IMDS is an in-guest HTTP endpoint, not part of the EC2 Smithy model. The recording shows, on the same guest and in the same probe, `/latest/meta-data/instance-id` answering 200 with the instance id and `/latest/meta-data/instance-life-cycle` answering 200 with `spot`, while the two interruption-notice paths `/latest/meta-data/spot/instance-action` and `/latest/meta-data/spot/termination-time` correctly answer 404 on a healthy instance.)
Emulator: with the Spot request `active`/`fulfilled` and the instance `running`, the guest is issued a valid IMDSv2 session token (44 bytes) and `/latest/meta-data/instance-id` answers 200 with the right instance id, but `/latest/meta-data/instance-life-cycle` answers HTTP 404 with an empty body. The category is simply absent from the metadata tree; it is not a token, routing or reachability failure, since the sibling categories on the same request are served.
Why: a client inside the instance cannot tell a Spot instance from an On-Demand one. Spot-aware software (interruption handlers, node labellers such as the Kubernetes/Karpenter and ECS capacity-provider agents, cost attribution agents) reads exactly this path; a 404 makes every instance look On-Demand, so interruption handling is never armed. A DescribeInstances field echoing what the request asked for does not substitute: this is the guest's own view of its purchase.
Fix: the EC2 instance-metadata (IMDS) data-plane handler — add the `instance-life-cycle` meta-data category, derived from the instance's purchase option (Spot request fulfilment vs. plain RunInstances), and list it in the `/latest/meta-data/` index. The interruption-notice paths under `/latest/meta-data/spot/` already behave correctly and should keep their 404-while-healthy behavior.
Traces: ec2.spotint-spot-request-fulfilment-boots-a-guest-that-reports-no-interruption-notice

## Evidence
Expected, from inside a running Spot instance with an IMDSv2 token: GET http://169.254.169.254/latest/meta-data/instance-life-cycle -> HTTP 200, body `spot`.
Actual (ec2.spotint-spot-request-fulfilment-boots-a-guest-that-reports-no-interruption-notice): HTTP 404, empty body.

Full in-guest probe output recorded at [healthy, fulfilled]:
  GUEST-TOKEN-BYTES 44
  GUEST-IID-STATUS 200
  GUEST-IID-BODY i-<instance id>
  GUEST-LIFECYCLE-STATUS 404      <- expected 200
  GUEST-LIFECYCLE-BODY            <- expected 'spot'
  GUEST-ACTION-STATUS 404         (correct while not interrupted)
  GUEST-ACTION-HAS-KEY no         (correct)
  GUEST-ACTION-HAS-VERB no        (correct)
  GUEST-TERMTIME-STATUS 404       (correct while not interrupted)
  GUEST-TERMTIME-HAS-ISO no       (correct)

AssertionError: [healthy, fulfilled] /meta-data/instance-life-cycle must answer 200 on a spot instance; the guest saw '404'.
The token and instance-id reads in the same probe prove IMDS itself is reachable and authenticated, so the 404 is the missing category and not a transport failure. The instance id above is a per-run value, not a requirement.

## Steps to Reproduce
1. Create a VPC (10.181.0.0/16) with a subnet (10.181.1.0/24) and a security group.
2. RequestSpotInstances (one-time, t3.micro, AL2023 AMI) into that subnet and poll DescribeSpotInstanceRequests until State `active` / Status `fulfilled`; wait for the fulfilled InstanceId to reach `running`.
3. In the guest, obtain an IMDSv2 token: PUT http://169.254.169.254/latest/api/token with X-aws-ec2-metadata-token-ttl-seconds.
4. With that token, GET http://169.254.169.254/latest/meta-data/instance-id (observe 200 + the instance id) and then GET http://169.254.169.254/latest/meta-data/instance-life-cycle.
5. Observe HTTP 404 with an empty body where AWS answers HTTP 200 with `spot`.

Replay key: ec2.spotint-spot-request-fulfilment-boots-a-guest-that-reports-no-interruption-notice
