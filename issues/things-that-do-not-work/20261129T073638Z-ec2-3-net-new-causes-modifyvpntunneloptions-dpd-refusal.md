Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.e2e-vpn-tunnel-option-out-of-range-rejected ec2.ec2-elastic-ip-association-moves-which-address-serves-the-instance ec2.ec2-security-group-ingress-decides-whether-the-instance-answers ec2.op-contract-modify-client-vpn-endpoint
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2.e2e-vpn-tunnel-option-out-of-range-rejected|run#19|AssertionError|assert message == "Invalid value specified for DPDTimeoutSeconds.", f"unexpected InvalidParameterValue message for DPDTimeoutSeconds=10: {message!r}"
Issue-Key: ec2.ec2-elastic-ip-association-moves-which-address-serves-the-instance|_poll_until#16|TimeoutError|raise TimeoutError(f"{description}: the run budget ended first; not graded")
Issue-Key: ec2.ec2-security-group-ingress-decides-whether-the-instance-answers|_poll_until#22|Timeout|time.sleep(interval_s)
Issue-Key: ec2.op-contract-modify-client-vpn-endpoint|_poll_until#25|Timeout|time.sleep(interval_s)
Issue-Commit: eb0e57278aff1e9d4d65bb616d1670c4dcbffccf

# ec2: 3 net-new causes — ModifyVpnTunnelOptions DPD refusal is re-worded, a launched instance's announced address serves nothing, and ModifyClientVpnEndpoint never settles its SelfServicePortal

> _Note: this issue was identified against the code base at commit `eb0e57278aff1e9d4d65bb616d1670c4dcbffccf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ModifyVpnTunnelOptions

## Description
Three net-new root causes in the ec2 behavioral surface. Each is listed separately below with its own failing check ids; all three must be closed before this issue is resubmitted.

=== Cause 1 of 3: ModifyVpnTunnelOptions re-words the InvalidParameterValue refusal for an out-of-range DPDTimeoutSeconds ===
AWS: Smithy (services/service-com-amazonaws-ec2-amazonec2) ModifyVpnTunnelOptions takes TunnelOptions: ModifyVpnTunnelOptionsSpecification; its member DPDTimeoutSeconds documents "Constraints: A value greater than or equal to 30." and "Default: 40". The ec2Query protocol models no typed error for it; the recorded refusal is HTTP 400 with Code InvalidParameterValue and Message exactly "Invalid value specified for DPDTimeoutSeconds." The whole message is fixed text apart from the member name, which is the member exactly as the model spells it (DPDTimeoutSeconds); AWS echoes neither the submitted value nor the bound.
Emulator: same code, different message — 'Value (10) for parameter dpdTimeoutSeconds is invalid. Expected: a value of at least 30.' It lower-camel-cases the member name to dpdTimeoutSeconds, echoes the request value and spells out the bound, none of which AWS's message for this class contains.
Why: a client that matches, logs or surfaces the refusal text sees a message AWS never emits, and the parameter it names is not the modeled member name, so error-text-driven handling and user-facing diagnostics diverge.
Fix: the tunnel-option validation/refusal rendering inside the ModifyVpnTunnelOptions handler (see Traces for the file).
Traces: ec2.e2e-vpn-tunnel-option-out-of-range-rejected. Handler: services/service-com-amazonaws-ec2-amazonec2/src/ops/modify_vpn_tunnel_options.rs (the op doc block claims it holds "the resulting tunnel to every bound its members publish" — the bound is enforced, only its wording diverges).

=== Cause 2 of 3: nothing answers on the address the control plane publishes for a running instance, so Elastic-IP remapping and security-group ingress gating are both unobservable ===
AWS: recorded behavior only. An instance launched into a public subnet with an auto-assigned public IPv4 (or an associated Elastic IP) and a security group that permits the probe's source on the listener port answers a TCP connection on that address and returns the nonce its userdata serves; AssociateAddress then moves which address serves it, and revoking the ingress rule stops the answer while leaving the instance running.
Emulator: neither leg ever completes. The Elastic-IP check fails with TimeoutError "DATAPLANE_UNIMPLEMENTED: the auto-assigned address <addr> serves the nonce: the run budget ended first; not graded" — the very first positive leg, before any remapping is attempted. The security-group check exhausts its whole budget on the same first positive leg (the one the check marks DATAPLANE_UNIMPLEMENTED). The addresses themselves are per-environment values and are not the requirement; the requirement is that the address DescribeInstances/DescribeAddresses publishes is the address that serves.
Why: a client cannot confirm reachability of an instance it launched, cannot verify that associating an Elastic IP changes which address serves it, and cannot verify that security-group ingress actually gates traffic rather than only being stored — the negative legs of such checks pass vacuously because nothing ever answers.
Fix: the instance data plane and its address publication (the guest network backing for RunInstances, AssociateAddress/DisassociateAddress) plus security-group enforcement on that path, not the control-plane records, which already read back correctly.
Traces: ec2.ec2-elastic-ip-association-moves-which-address-serves-the-instance, ec2.ec2-security-group-ingress-decides-whether-the-instance-answers. Related but NOT covering these checks: open issues 20261107T075601Z-ec2-no-instance-ever-presents-a-guest.md and 20261113T123420Z-ec2-data-plane-a-launched-guest-never-runs.md describe neighbouring symptoms; neither carries these two replay keys.

=== Cause 3 of 3: the ModifyClientVpnEndpoint round trip never settles ===
AWS: Smithy ModifyClientVpnEndpoint accepts ClientVpnEndpointId (required), Description and SelfServicePortal (enum) and answers Return=true; recorded behavior: a freshly created endpoint reaches Status.Code pending-associate (or available) within a couple of minutes, DryRun=true is refused DryRunOperation with "Request would have succeeded, but DryRun flag is set.", an unknown id is refused InvalidClientVpnEndpointId.NotFound with "Endpoint <ClientVpnEndpointId> does not exist" (fixed text around the id taken from the request), and once SelfServicePortal=enabled is applied DescribeClientVpnEndpoints reports the new Description and a populated SelfServicePortalUrl.
Emulator: the check reaches no graded assertion at all — it exhausts its budget inside a poll ("Check timed out after 60.0s", no assertion reached). Hypothesis: either the created endpoint's Status.Code never leaves its initial value so the post-create poll never satisfies, or SelfServicePortal="enabled" is accepted without DescribeClientVpnEndpoints ever exposing SelfServicePortalUrl, so the post-modify poll never satisfies. Neither the model nor the recording states which; both are states the emulator owns.
Why: a client that enables the self-service portal (or merely waits for a new Client VPN endpoint to become usable) waits forever on a state the emulator never reaches, and the endpoint's DryRun / not-found refusals are never exercised.
Fix: the Client VPN endpoint state machine and the SelfServicePortalUrl derivation — the ModifyClientVpnEndpoint handler and the DescribeClientVpnEndpoints projection (services/service-com-amazonaws-ec2-amazonec2/src/ops/modify_client_vpn_endpoint.rs, .../describe_client_vpn_endpoints.rs).
Traces: ec2.op-contract-modify-client-vpn-endpoint.

## Evidence
Cause 1 — ec2.e2e-vpn-tunnel-option-out-of-range-rejected [mismatch]:
  expected: code InvalidParameterValue, message "Invalid value specified for DPDTimeoutSeconds."
  actual:   code InvalidParameterValue, message 'Value (10) for parameter dpdTimeoutSeconds is invalid. Expected: a value of at least 30.'
  AssertionError: unexpected InvalidParameterValue message for DPDTimeoutSeconds=10: 'Value (10) for parameter dpdTimeoutSeconds is invalid. Expected: a value of at least 30.'

Cause 2 — ec2.ec2-elastic-ip-association-moves-which-address-serves-the-instance [error]:
  TimeoutError: DATAPLANE_UNIMPLEMENTED: the auto-assigned address 127.0.0.2 serves the nonce: the run budget ended first; not graded
  (raised from _poll_until(lambda: _http_get(ctx, original_ip), ...) — the first leg that requires a completed connection)
  ec2.ec2-security-group-ingress-decides-whether-the-instance-answers [mismatch]:
  Error: Check timed out after 60.0s — the check's DATAPLANE_MARKER leg ("the connection MUST complete") is the only blocking leg; the legs asserting no connection are satisfied vacuously by a target with no listener.
  expected: a TCP connect to the instance's published public/elastic address returns the guest's nonce
  actual:   no connection ever completes on any announced address

Cause 3 — ec2.op-contract-modify-client-vpn-endpoint [mismatch]:
  Error: Check timed out after 60.0s (no assertion reached)
  blocking polls in the check: Status.Code in {available, pending-associate} (timeout 120 s) after CreateClientVpnEndpoint, then DescribeClientVpnEndpoints SelfServicePortalUrl non-empty (timeout 600 s) after ModifyClientVpnEndpoint(SelfServicePortal="enabled").
  expected: Return=true, then Description updated and SelfServicePortalUrl populated
  actual:   the poll never satisfies inside the run budget

## Steps to Reproduce
Cause 1: CreateCustomerGateway + CreateVpnGateway + CreateVpnConnection(Type=ipsec.1, Options.StaticRoutesOnly=true); wait for State=available with VgwTelemetry; call ModifyVpnTunnelOptions(VpnConnectionId=<id>, VpnTunnelOutsideIpAddress=<telemetry OutsideIpAddress>, TunnelOptions={DPDTimeoutSeconds: 10}, SkipTunnelReplacement=true) and read Error.Code/Error.Message.

Cause 2: RunInstances t3.micro from the AL2023 SSM alias into a public subnet with an internet gateway and a security group allowing TCP 80 from the probe, with userdata serving a nonce on port 80; TCP-connect to the instance's auto-assigned public IPv4 (DescribeInstances PublicIpAddress) and read the nonce. Then AllocateAddress + AssociateAddress and connect to the new address; then RevokeSecurityGroupIngress and connect again.

Cause 3: ImportCertificate a self-signed cert into ACM; CreateClientVpnEndpoint(ClientCidrBlock=10.213.0.0/22, ServerCertificateArn=<arn>, AuthenticationOptions=[certificate-authentication with MutualAuthentication], ConnectionLogOptions={Enabled:false}); poll DescribeClientVpnEndpoints until Status.Code is available/pending-associate; ModifyClientVpnEndpoint(ClientVpnEndpointId=<id>, DryRun=true) then with ClientVpnEndpointId="cvpn-endpoint-000000000000000"; then ModifyClientVpnEndpoint(Description=<new>, SelfServicePortal="enabled") and poll DescribeClientVpnEndpoints for SelfServicePortalUrl.
