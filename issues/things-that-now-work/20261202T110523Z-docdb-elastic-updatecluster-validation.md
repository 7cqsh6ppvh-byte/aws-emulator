Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 95c54b6354dc44666e57d17a681ffaf162a1c6d1

# A changed admin credential is never re-judged on an already-open data-plane session, although the command layer says it is in force on that session's next command

_Filed: 2026-12-02T11:05:23Z_
_Operation: UpdateCluster | Class: validation_

> _Note: this issue was identified against the code base at commit `95c54b6354dc44666e57d17a681ffaf162a1c6d1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateCluster` re-derives the cluster endpoint's SCRAM credential whenever it applies a change (`refresh_credentials`), and both the handler and the data plane state that an already-open MongoDB session is judged by that credential on its NEXT command. The command layer does not do this. The only per-command identity check is `session.is_authenticated()`, which reads a sticky `Option<String>` set once when the SASL exchange held (`ClusterSession::admit`) and cleared only by an explicit `logout`. The credential the facts carry is read on every command but is consulted nowhere except `hello`/`saslStart`/`saslContinue`.

Consequence: after `UpdateCluster` rotates `adminUserPassword` — or switches `authType` to `SECRET_ARN`, for which `credentials_for` returns `None` so the endpoint holds no credential at all — a connection that authenticated with the superseded credential keeps reading and writing that cluster's documents indefinitely. The crate itself calls serving documents to a session the cluster cannot authenticate the thing it must never do (`AUTH_PLAIN_TEXT` doc: "its endpoint authenticates nobody — never the other way round, which would serve a cluster's documents to a session that presented nothing"). The sibling per-command fact IS enforced: the very next lines refuse a command when `facts.exists`/`facts.serving` moved (cluster stopped or deleted), so the credential is the one fact in that list the gate skips.

A fresh connection is judged correctly — only sessions open across the update are affected.

## Evidence

The rule, stated by the module whose code breaks it — services/service-com-amazonaws-docdbelastic-chimeradblionfishservicelambda/src/state/cluster_data_plane/commands.rs:22-26:
```
//! Every fact a command is judged by is read from the control-plane STORE on each command
//! rather than captured when the connection was accepted ([`super::ClusterSocket::facts`]), so
//! a change the control plane makes while a session is open — the cluster stopped, the
//! administrator's password changed, the cluster deleted — is in force on the next command
//! that session sends.
```

Restated at the point of use — src/ops/update_cluster.rs:325-332:
```
        // The credential the cluster's endpoint authenticates a session against is derived
        // from the administrator's password and the authentication type, so an update that
        // changed either is the credential a LATER session has to present
        // (`state::cluster_data_plane`). Sessions already open are judged by it on their next
        // command, because the facts a command is judged by are read per command.
        if applied {
            state::cluster_data_plane::refresh_credentials(&guard, &input.cluster_arn);
        }
```
and by the helper itself — src/state/cluster_data_plane.rs:461-464:
```
/// What needs it is `UpdateCluster`: a changed `adminUserPassword` is the password a later
/// session has to present, and a changed `authType` decides whether there is a password to
/// present at all. Sessions already open are judged by the credential on their next command,
/// because the facts are read per command.
```

The code under it — src/state/cluster_data_plane/commands.rs:138-150 (the ONLY per-command identity gate, followed by the fact that IS re-judged):
```
    // The cluster authorizes nothing for a connection that presented no credential: the
    // document commands below are reached only by a session that completed the exchange.
    if !session.is_authenticated() {
        return Err(refusal::authorization_failed());
    }
    // A command outside the handshake is served only while the cluster is up: one still being
    // created, being changed or stopped has no engine to answer out of yet.
    if !facts.exists || !facts.serving {
        return Err(refusal::illegal_operation(format!(
            "not serving: the elastic cluster behind this endpoint is {}",
            facts.status
        )));
    }
```
`facts.credentials` is never compared here. The flag it asks is sticky — src/state/cluster_data_plane/session.rs:73-76:
```
    #[must_use]
    pub fn is_authenticated(&self) -> bool {
        self.authenticated.is_some()
    }
```
set once at src/state/cluster_data_plane/session.rs:55-61 (`admit`) and cleared only by `forget()` (`logout`, commands.rs:128-131).

Why the SECRET_ARN case matters — src/state/cluster_data_plane.rs:79-86:
```
/// A cluster created with `SECRET_ARN` carries the ARN of a secret rather than a password, so
/// this emulator derives no credential for it and its endpoint authenticates nobody — never
/// the other way round, which would serve a cluster's documents to a session that presented
/// nothing.
```
with `credentials_for` returning `None` for any non-`PLAIN_TEXT` `authType` (src/state/cluster_data_plane.rs:161-173), which `refresh_credentials` then stores (src/state/cluster_data_plane.rs:475-479).

Test coverage: tests/all/cluster_mongo_data_plane.rs:1265 (`the_endpoint_refuses_an_unauthenticated_command_an_unknown_user_and_a_wrong_password`) exercises refusals at AUTHENTICATION time only; a grep of that file for `UpdateCluster` returns no match, so nothing pins the behaviour of an open session across a credential change.

## Steps to Reproduce

1. POST /cluster with authType PLAIN_TEXT, adminUserName `docdbadmin`, adminUserPassword `a-Secret-99`; read `cluster.clusterEndpoint` from the response.
2. Open a TLS MongoDB connection to that endpoint and run the SCRAM-SHA-1 exchange with `docdbadmin` / `a-Secret-99`; send an `insert` and observe `ok: 1`.
3. KEEP that connection open. Call PUT /cluster/{clusterArn} with {"adminUserPassword":"b-Secret-77"} (or with {"authType":"SECRET_ARN"}) → 200.
4. On the SAME still-open connection send another document command (e.g. `find` on the collection just written).
5. Expected per src/state/cluster_data_plane/commands.rs:22-26 ("the administrator's password changed … is in force on the next command that session sends"): the command meets the endpoint's authorization refusal, as it would for a credential the cluster does not hold.
6. Actual: the command is served `ok: 1` — `is_authenticated()` is still true from the first exchange, and `facts.credentials` is never compared on a document command. With authType switched to SECRET_ARN the endpoint holds NO credential at all and still serves the session.
