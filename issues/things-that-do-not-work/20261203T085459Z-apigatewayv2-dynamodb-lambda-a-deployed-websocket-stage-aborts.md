Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2__dynamodb__lambda.wsduplex-connect-denial-rejects-handshake
Issue-Key: apigatewayv2__dynamodb__lambda.wsduplex-connect-denial-rejects-handshake|_ws_recv_exact#21|BrokenPipeError|chunk = sock.recv(n - len(buf))
Issue-Commit: 5df89a88648f250c32f3668f018002a02638e56f

# apigatewayv2__dynamodb__lambda: a deployed WEBSOCKET stage aborts the TLS connection (BrokenPipeError on read) instead of answering the $connect handshake, so a $connect 403 refusal is never delivered (1 cause)

> _Note: this issue was identified against the code base at commit `5df89a88648f250c32f3668f018002a02638e56f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
$connect

## Description
This issue carries ONE root cause. Cause 1 of 1 must be closed before submitting.

Cause 1 of 1: on a deployed apigatewayv2 WEBSOCKET stage the emulator's execute-api data plane tears the TLS session down in the middle of the exchange, so the client's next read raises `BrokenPipeError: [Errno 32] Broken pipe` out of `ssl.SSLSocket.recv` -> `read` instead of receiving an HTTP handshake response (101 Switching Protocols, or the $connect integration's non-2xx status) or a WebSocket frame. The check dies as an [error] with that unhandled OSError before reaching any assertion. Failing check id: apigatewayv2__dynamodb__lambda.wsduplex-connect-denial-rejects-handshake.

AWS: recorded behavior only for the wire sequence — the RFC 6455 opening handshake, route selection and frame routing are the execute-api data plane and are not modelled operations. Model facts used (Smithy, services/service-com-amazonaws-apigatewayv2-apigatewayv2/smithy-model/com-amazonaws-apigatewayv2-apigatewayv2.json): CreateApi.ProtocolType is @required and targets enum ProtocolType (WEBSOCKET | HTTP); CreateApi.RouteSelectionExpression selects the route from a frame; CreateApi output ApiEndpoint is the API's default execute-api endpoint, to which the stage name is appended to form the deployed stage address; CreateRoute.RouteKey is @required (here $connect / $disconnect / $default); CreateStage.StageName is @required; push-back is ApiGatewayManagementApi PostToConnection (POST /@connections/{ConnectionId}, restJson1). On the wire AWS always ANSWERS on the socket and never half-closes it under an in-flight read, in two classes: (a) an admitted handshake against the deployed stage path is answered `HTTP/1.1 101 Switching Protocols` with a `Sec-WebSocket-Accept` header derived from the client's `Sec-WebSocket-Key`, $connect is invoked with requestContext.connectionId / domainName / stage and the request's queryStringParameters, and a later TEXT frame (opcode 0x1) is routed to $default which pushes back on the same socket; (b) a REFUSED handshake — the same API and stage with a $connect integration returning {"statusCode": 403, "body": "denied"} — is answered on that socket with HTTP status 403, NO `Sec-WebSocket-Accept` header, and a body that is the integration's own body bytes, after which the socket is closed; the integration still ran and was given a connection id, no admitted connection is registered for that handshake, a frame written into the refused socket never reaches $default, and the refusal is connection-scoped (a socket admitted earlier still round-trips and a fresh un-denied handshake still reaches 101). The fixed requirements are: the status (101 vs the integration's 403), the presence/absence of Sec-WebSocket-Accept, the body being the integration's and not a gateway-synthesised one, and that the peer answers before closing. Variable parts come from the request and emulator state: the api id, stage name, connection id, the query-string marker, digests, host and port — none of a single recording's values is part of the requirement.

Emulator: the connection is destroyed instead of answered. The replay detail ends in:
  File "ssl.py", line 1245, in recv
    return self.read(buflen)
  File "ssl.py", line 1118, in read
    return self._sslobj.read(len)
  BrokenPipeError: [Errno 32] Broken pipe
Every read in this check is a plain `sock.recv` on the TLS-wrapped stage socket (the handshake head loop, the frame reader, and the refusal-body reader), so a broken pipe raised there means the emulator reset/half-closed the TLS session while the client was waiting for a handshake response or a frame. No status line, no header block, no body and no frame is delivered; the control-plane setup (DynamoDB CreateTable, Lambda create, CreateApi ProtocolType=WEBSOCKET with RouteSelectionExpression='$request.body.action', AWS_PROXY CreateIntegration, CreateRoute for $connect/$disconnect/$default, lambda AddPermission, CreateDeployment, CreateStage) completes.

Why: a client gets a transport-level failure where AWS gives it an HTTP answer. A WebSocket client library surfaces this as a connection error with no status code, so the two outcomes a caller must distinguish — admitted (101) and refused by $connect (403 plus the integration's body) — are both unobservable, and connect-time authorization cannot be exercised or reported. An aborted connection is also indistinguishable from an over-permissive gateway that ignored the $connect status code, because no response carries the decision.

Fix: the execute-api data-plane front door and the apigatewayv2 WebSocket session layer that owns the upgraded socket. It must write a complete HTTP response (or frame) onto the TLS connection before closing: 101 + Sec-WebSocket-Accept on a 2xx $connect with frames routed by the route-selection expression; on a non-2xx $connect, that HTTP status with no Sec-WebSocket-Accept, the integration's body, then close, registering no connection and routing no later bytes from that socket. Any internal error on that path must be serialised as an HTTP response rather than dropping the connection.

Note on existing issues: 20261203T050445Z-apigatewayv2-dynamodb-lambda-the-websocket-execute-api-data.md describes this same BrokenPipeError symptom on this same check and is open, and 20261030T133237Z-apigatewayv2-dynamodb-lambda-a-connect-integration-returning-statuscode.md, 20261027T160731Z- and 20261027T173333Z-...connect-denial-websocket-leg*.md cover the same $connect-denial leg under the older handshake-timeout symptom. The suite did NOT mark this check ALREADY FILED or OWNED by any of them in this replay, so the check is unclaimed and is filed here; a fixer should close it together with that prior issue if they share one cause.

Traces: apigatewayv2__dynamodb__lambda.wsduplex-connect-denial-rejects-handshake.

## Evidence
Expected (AWS):
- Un-denied handshake against the deployed WEBSOCKET stage address (<ApiEndpoint>/<stage>?marker=<m>) -> response line `HTTP/1.1 101 Switching Protocols` carrying `Sec-WebSocket-Accept`; $connect records a conn#<marker> row with a non-empty connectionId; a TEXT frame round-trips back via PostToConnection on the same socket.
- Same stage with ?marker=<m>&deny=1 and a $connect integration returning {"statusCode": 403, "body": "denied"} -> an HTTP response IS written on that socket: status 403, no `sec-websocket-accept` header in the head, body exactly the integration's body bytes; then the socket closes. A denied#<marker> row exists with a non-empty connectionId; no conn#<marker> row appears; a frame pushed into the refused socket produces no msg#<sha256> row; the previously admitted socket still round-trips and a fresh un-denied handshake still reaches 101.

Actual (emulator): apigatewayv2__dynamodb__lambda.wsduplex-connect-denial-rejects-handshake is reported [error] with the detail ending:
  File "ssl.py", line 1245, in recv
    return self.read(buflen)
  File "ssl.py", line 1118, in read
    return self._sslobj.read(len)
  BrokenPipeError: [Errno 32] Broken pipe
No HTTP status line, header block, body or WebSocket frame is received — the peer tore the TLS connection down under an in-flight read, so the 403 / no-Sec-WebSocket-Accept / b'denied'-body assertions, the denied# row that proves $connect ran, and the absence-of-$default evidence are all unreached.

Model facts used: CreateApi.ProtocolType @required, enum ProtocolType [WEBSOCKET, HTTP]; CreateApi.RouteSelectionExpression; CreateApi output ApiEndpoint; CreateRoute.RouteKey @required; CreateStage.StageName @required; ApiGatewayManagementApi PostToConnection POST /@connections/{ConnectionId} (restJson1).

Per-run values that are NOT requirements: the generated api id, stage name, connection id, the unique_name markers (wsduplex-allow-*, wsduplex-deny-*, wsduplex-refused-*, wsduplex-after-*), their sha256 digests, host, port and timestamps.

## Steps to Reproduce
1. Boot the emulator and replay apigatewayv2__dynamodb__lambda.wsduplex-connect-denial-rejects-handshake from the behavioral suite.
2. Create a DynamoDB table and a Lambda whose handler, on routeKey '$connect', reads queryStringParameters and returns {"statusCode": 403, "body": "denied"} when deny=1 (writing a denied#<marker> row first) and {"statusCode": 200} otherwise (writing conn#<marker>); on '$default' it writes msg#<sha256(payload)> and calls PostToConnection on requestContext.connectionId.
3. CreateApi(ProtocolType='WEBSOCKET', RouteSelectionExpression='$request.body.action'); create an AWS_PROXY integration on that function; CreateRoute for $connect, $disconnect and $default; lambda AddPermission for apigateway.amazonaws.com; CreateDeployment; CreateStage(StageName='dev').
4. Open a TLS connection to the deployed stage address and send an RFC 6455 handshake (GET <stage path>?marker=<m> HTTP/1.1 with Upgrade: websocket, Connection: Upgrade, Sec-WebSocket-Key, Sec-WebSocket-Version: 13), then recv the response head.
5. Repeat with ?marker=<m>&deny=1 and recv the refusal head and body.
6. Observe that a recv on the TLS socket raises BrokenPipeError [Errno 32] instead of returning a response head/body or a frame.
