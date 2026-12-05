Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2.e2e-vpn-tunnel-cert-rotation-flow
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|ModifyVpnTunnelCertificate|UnsupportedOperation
Issue-Commit: 690f58edf65f95da08a4cb9eeda0cddac3492761

# ec2: ModifyVpnTunnelCertificate's UnsupportedOperation refusal on a PSK tunnel is re-worded ("VPN connection ... Certificate Based VPN connection" instead of "VPN Connection ... Certificate Based VPN.")

> _Note: this issue was identified against the code base at commit `690f58edf65f95da08a4cb9eeda0cddac3492761`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ModifyVpnTunnelCertificate

## Description
Cause 1 of 1: ModifyVpnTunnelCertificate refuses a pre-shared-key (non certificate-based) Site-to-Site VPN tunnel with the right HTTP status and the right error code, but with a re-worded message.

AWS: recorded behavior only for the message text. Smithy (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json): ModifyVpnTunnelCertificate input members VpnConnectionId (VpnConnectionId) and VpnTunnelOutsideIpAddress (String) are both @required/@clientOptional, output ModifyVpnTunnelCertificateResult$VpnConnection, and the operation declares NO modeled errors — so the refusal is an ec2Query common error and the model states nothing about its text. The recording shows a 400 with Error Code `UnsupportedOperation` and Message exactly:
  `The VPN Connection <VpnConnectionId> is not a Certificate Based VPN.`
That message is a template: the fixed text is `The VPN Connection ` + ` is not a Certificate Based VPN.` (capital C in "Connection", the noun phrase ending at "VPN", terminated by a full stop); the ONLY variable part is the VpnConnectionId taken verbatim from the request. The condition is a property of the connection, not of one recording: a connection whose two ends authenticate with a pre-shared key presents no tunnel endpoint certificate, so there is nothing for this call to rotate.

Emulator: the status (400) and the code (`UnsupportedOperation`) match, but the message is
  `The VPN connection <VpnConnectionId> is not a Certificate Based VPN connection`
— it lowercases "connection", appends a trailing ` connection` after "Certificate Based VPN", and drops the terminating full stop. Everything else about the call is right: CertificateArn in VgwTelemetry is left unchanged by the rejected call.

Why: a client that branches on, logs, or asserts the refusal text (the behavioral check does exactly this, and operators' runbooks and log scrapers do the same) sees an error it cannot match against AWS's. An error message is part of the contract for a refusal AWS models no error shape for — the code alone does not distinguish "not certificate-based" from the other UnsupportedOperation conditions on this surface, so the text is the only discriminator a client has.

Fix: the message belongs to the refusal constructor behind this operation's handler — `state::unsupported_vpn_tunnel_certificate(&input.vpn_connection_id)`, reached from the handler's PSK branch. The handler's control flow and the error classification are correct; only the rendered text needs to match AWS's wording, with the connection id interpolated from the request.

Related but NOT covering this: open issues 20261114T033033Z-ec2-vpn-and-client-vpn-refusal-paths-10.md and 20261129T073638Z-ec2-3-net-new-causes-modifyvpntunneloptions-dpd-refusal.md cover other VPN refusal paths (ModifyVpnConnectionOptions / ModifyVpnTunnelOptions / ModifyVpnConnection / ReplaceVpnTunnel); neither carries ModifyVpnTunnelCertificate or this check's replay key.

Traces: check ec2.e2e-vpn-tunnel-cert-rotation-flow (suite heading `### ec2`).

## Evidence
Failing check: [mismatch] ec2.e2e-vpn-tunnel-cert-rotation-flow

Replay output:
  File "check_ec2_e2e_vpn_tunnel_cert_rotation_flow.py", line 92, in run
    assert message == f"The VPN Connection {conn_id} is not a Certificate Based VPN."
  AssertionError: expected the specific 'not a Certificate Based VPN' refusal, got: 'The VPN connection vpn-0000000000000007c is not a Certificate Based VPN connection'

Expected (AWS, template): HTTP 400, Code `UnsupportedOperation`, Message `The VPN Connection {VpnConnectionId} is not a Certificate Based VPN.`
  - fixed text: "The VPN Connection " ... " is not a Certificate Based VPN."
  - variable part: {VpnConnectionId}, copied from the request (the literal vpn-0000000000000007c in this run is one run's value, not part of the requirement).

Actual (emulator): HTTP 400, Code `UnsupportedOperation` (correct), Message `The VPN connection {VpnConnectionId} is not a Certificate Based VPN connection`
  - diverging fixed text: "VPN connection" (lowercase c) vs "VPN Connection"; trailing " connection" present; terminating "." absent.

The preceding assertion in the same check (code == "UnsupportedOperation") passed, and the follow-up assertion that the rejected call left VgwTelemetry[].CertificateArn unchanged was never reached because the message assertion failed first.

## Steps to Reproduce
1. CreateCustomerGateway (BgpAsn=65000, PublicIp any, Type=ipsec.1) and wait for State=available.
2. CreateVpnGateway (Type=ipsec.1) and wait for State=available.
3. CreateVpnConnection with that customer gateway and VPN gateway, Type=ipsec.1, Options={StaticRoutesOnly: true} — i.e. a pre-shared-key connection, with no CertificateArn on the customer gateway.
4. Wait until DescribeVpnConnections reports State=available with at least one VgwTelemetry entry; take tunnel_ip = VgwTelemetry[0].OutsideIpAddress.
5. Call ModifyVpnTunnelCertificate(VpnConnectionId=<conn>, VpnTunnelOutsideIpAddress=tunnel_ip).
6. Inspect the error: the code is UnsupportedOperation (correct) but the message reads "The VPN connection <conn> is not a Certificate Based VPN connection" instead of AWS's "The VPN Connection <conn> is not a Certificate Based VPN.".

Re-replay: ec2.e2e-vpn-tunnel-cert-rotation-flow
