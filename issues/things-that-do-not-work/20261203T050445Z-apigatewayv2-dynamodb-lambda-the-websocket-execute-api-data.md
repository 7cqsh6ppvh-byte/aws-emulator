Issue-Severity: HIGH
Issue-Commit: fd5eacb8bce7143f233d4b4acae0787d77619473

# apigatewayv2__dynamodb__lambda: the WEBSOCKET execute-api data plane tears the TLS connection down mid-exchange (BrokenPipeError on read) instead of answering the $connect handshake / routing frames (1 cause)

> _Note: this issue was identified against the code base at commit `fd5eacb8bce7143f233d4b4acae0787d77619473`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
$connect

## Description
This issue carries ONE root cause. Cause 1 of 1 must be closed before submitting.

Cause 1 of 1: on a deployed apigatewayv2 WEBSOCKET stage the emulator's execute-api data plane aborts the TLS connection in the middle of the exchange, so the client's next read on the socket raises `BrokenPipeError: [Errno 32] Broken pipe` out of `ssl.SSLSocket.recv` -> `read` instead of receiving an HTTP handshake response (101 or the $connect integration's non-2xx) or a WebSocket frame. The check dies as an [error] with that unhandled OSError rather than reaching any of its assertions. Failing check id: apigatewayv2__dynamodb__lambda.wsduplex-connect-denial-rejects-handshake.

AWS: recorded behavior only for the wire sequence — the RFC 6455 opening handshake, route selection and frame routing are the execute-api data plane and are not modelled operations. Model facts used (apigatewayv2, services/service-com-amazonaws-apigatewayv2-apigatewayv2/smithy-model/com-amazonaws-apigatewayv2-apigatewayv2.json): CreateApi.ProtocolType is @required and targets enum ProtocolType (WEBSOCKET | HTTP); CreateApi.RouteSelectionExpression selects the route from the frame; CreateApi output ApiEndpoint is the API's default execute-api endpoint, to which the stage name is appended to form the deployed stage path; CreateRoute.RouteKey is @required (here $connect / $disconnect / $default); CreateStage.StageName is @required. Push-back is ApiGatewayManagementApi PostToConnection (POST /@connections/{ConnectionId}, restJson1).

What AWS does on the wire, in two classes, and in both cases it ANSWERS on the socket — it never half-closes it under an in-flight read:
(a) Admitted handshake: a handshake against the deployed stage path is answered `HTTP/1.1 101 Switching Protocols` with a `Sec-WebSocket-Accept` header derived from the client's `Sec-WebSocket-Key`; $connect is invoked with requestContext.connectionId / requestContext.domainName / requestContext.stage and with queryStringParameters carrying the request's query string; an integration returning {"statusCode": 200} admits the socket; a subsequent client TEXT frame (opcode 0x1) is routed to $default, which pushes back on the same socket via PostToConnection.
(b) Refused handshake (the behavior under test): the same API and stage with query parameter deny=1, so $connect returns {"statusCode": 403, "body": "denied"}. AWS refuses the upgrade with an HTTP response on that socket: status 403 (not 101), NO `Sec-WebSocket-Accept` header, and the response body is the $connect integration's own body bytes, after which the socket is closed. The integration nonetheless ran and was given a connection id; no admitted connection exists for that handshake; a frame written into the refused socket never reaches $default; and the refusal is connection-scoped (a socket admitted before it still round-trips, and a fresh un-denied handshake still reaches 101). The FIXED requirements here are: status 403, the absence of Sec-WebSocket-Accept, the body being the integration's body and not a gateway-synthesised one, and that the peer answers before closing. The marker strings, generated api id, stage name, connection id, sha256 digests, host and port in the recording are per-run values and are not requirements.

Emulator: the connection is destroyed instead of answered. The replay ends in:
  File "ssl.py", line 1245, in recv
    return self.read(buflen)
  File "ssl.py", line 1118, in read
    return self._sslobj.read(len)
  BrokenPipeError: [Errno 32] Broken pipe
Every read in this check is a plain `sock.recv` on the TLS-wrapped stage socket — the handshake head loop in `_ws_handshake`, `_ws_recv_exact` under `_ws_recv_text`, and `_read_body` — so a broken pipe raised there means the emulator reset/half-closed the TLS session while the client was waiting for the handshake response or for a frame. No HTTP status line, no header block and no frame is delivered, so the check never reaches its 403 / no-Sec-WebSocket-Accept / b'denied'-body assertions, nor the denied# row that proves $connect ran, nor the absence-of-$default evidence. Note that this is a CHANGE of symptom, not the old one: the stage's control-plane setup completes and the TCP+TLS connection is now established (8 of the 9 checks under this heading pass), where previously nothing answered at all.

Why: a client gets a transport-level failure where AWS gives it an HTTP answer. A WebSocket client library surfaces this as a connection error with no status code, so the two outcomes a caller must distinguish — admitted (101) and refused by $connect (403 + the integration's body) — are both unobservable, and connect-time authorization and its error handling cannot be exercised or reported. Worse, an aborted connection is indistinguishable from an over-permissive gateway that ignored the $connect status code, because no response carries the decision.

Fix: the execute-api data-plane front door and the apigatewayv2 WebSocket session layer that owns the upgraded socket. It must write a complete HTTP response (or frame) onto the TLS connection before closing it: answer 101 + Sec-WebSocket-Accept on a 2xx $connect and route frames via the route-selection expression; on a non-2xx $connect answer that HTTP status with no Sec-WebSocket-Accept, write the integration's body, then close, registering no connection and routing no later bytes from that socket. Any internal error on that path must be serialised as an HTTP response rather than dropping the connection.

Note on existing issues: 20261030T133237Z-apigatewayv2-dynamodb-lambda-a-connect-integration-returning-statuscode.md, 20261027T160731Z-apigatewayv2-dynamodb-lambda-the-connect-denial-websocket-leg.md and 20261027T173333Z-apigatewayv2-dynamodb-lambda-the-connect-denial-websocket-leg-68dc11.md all describe this same $connect-denial leg and are open, but their replay key is the old 150 s handshake-poll timeout (`_ws_handshake#4|Timeout|sock = socket.create_connection(...)`), and the suite did NOT mark this check as OWNED by any of them in this replay — the failure now surfaces as an unhandled BrokenPipeError on a TLS read, a different key — so the check is unclaimed and is filed here.

Traces: apigatewayv2__dynamodb__lambda.wsduplex-connect-denial-rejects-handshake.

## Evidence
Expected (AWS):
- Un-denied handshake against the deployed WEBSOCKET stage path (wss://<api-id>.execute-api.<region>.<host>/<stage>?marker=<m>) -> response line `HTTP/1.1 101 Switching Protocols` with a `Sec-WebSocket-Accept` header; $connect writes conn#<marker> with a non-empty connectionId; a TEXT frame round-trips back through PostToConnection on the same socket.
- Same stage with ?marker=<m>&deny=1 and a $connect integration returning {"statusCode": 403, "body": "denied"} -> an HTTP response IS written on that socket: status 403, no `sec-websocket-accept` in the head, body exactly the integration's body bytes; then the socket is closed. A denied#<marker> row exists with a non-empty connectionId; no conn#<marker> row appears; a frame pushed into the refused socket produces no msg#<sha256> row; the previously admitted socket still round-trips and a fresh un-denied handshake still reaches 101.

Actual (emulator): apigatewayv2__dynamodb__lambda.wsduplex-connect-denial-rejects-handshake is reported [error] with the replay detail ending:
  File "ssl.py", line 1245, in recv
    return self.read(buflen)
  File "ssl.py", line 1118, in read
    return self._sslobj.read(len)
  BrokenPipeError: [Errno 32] Broken pipe
No HTTP status line, no header block, no body and no WebSocket frame is received — the peer tore the TLS connection down under an in-flight read. Control-plane setup (DynamoDB CreateTable, Lambda create, CreateApi ProtocolType=WEBSOCKET with RouteSelectionExpression='$request.body.action', AWS_PROXY CreateIntegration, CreateRoute for $connect/$disconnect/$default, lambda AddPermission, CreateDeployment, CreateStage) completed.

Model facts used: apigatewayv2 CreateApi.ProtocolType @required, enum ProtocolType [WEBSOCKET, HTTP]; CreateApi.RouteSelectionExpression; CreateApi output ApiEndpoint (default execute-api endpoint, stage appended); CreateRoute.RouteKey @required; CreateStage.StageName @required; ApiGatewayManagementApi PostToConnection POST /@connections/{ConnectionId} (restJson1).

Per-run values that are NOT requirements: the generated api id, stage name, connection id, the unique_name markers (wsduplex-allow-*, wsduplex-deny-*, wsduplex-refused-*, wsduplex-after-*), their sha256 digests, host, port and timestamps.

## Steps to Reproduce
1. Boot the emulator and replay apigatewayv2__dynamodb__lambda.wsduplex-connect-denial-rejects-handshake from the behavioral suite.
2. Create a DynamoDB table and a Lambda whose handler, on routeKey '$connect', reads queryStringParameters and returns {"statusCode": 403, "body": "denied"} when deny=1 (writing a denied#<marker> row first) and {"statusCode": 200} otherwise (writing a conn#<marker> row); on '$default' it writes msg#<sha256(payload)> and calls PostToConnection back on requestContext.connectionId.
3. CreateApi(ProtocolType='WEBSOCKET', RouteSelectionExpression='$request.body.action'); create an AWS_PROXY integration on that function; CreateRoute for $connect, $disconnect and $default; lambda AddPermission for apigateway.amazonaws.com; CreateDeployment; CreateStage(StageName='dev').
4. Open a TLS connection to the deployed stage address and send an RFC 6455 handshake (GET <stage path>?marker=<m> HTTP/1.1 with Upgrade: websocket, Connection: Upgrade, Sec-WebSocket-Key, Sec-WebSocket-Version: 13), then recv for the response head.
5. Repeat the handshake with ?marker=<m>&deny=1 and recv for the refusal head and body.
6. Observe that a recv on the TLS socket raises BrokenPipeError [Errno 32] instead of returning a response head/body or a frame, so none of the 101/403, Sec-WebSocket-Accept, integration-body, denied#-row or absence-of-$default assertions is ever reached.
