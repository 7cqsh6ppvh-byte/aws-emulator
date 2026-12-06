// SPDX-License-Identifier: CC0-1.0

//! The HOSTNAME a pod's containers report, and the program that reports it.
//!
//! # The rule this module implements
//!
//! A pod has a hostname, and its containers can ask for it: `PodSpec.hostname`
//! "specifies the hostname of the Pod. If not specified, the pod's hostname will be set
//! to a system-defined value" — on Kubernetes that value is the POD's own name, which
//! is why a workload that writes `$(hostname)` into a file or a log line reports the pod
//! it ran in. The kubelet puts that same name in the container's environment under
//! [`HOSTNAME_VARIABLE`], which is the variable a program reads instead of running a
//! command for it.
//!
//! The FULLY QUALIFIED name is the pod's only where the pod has a subdomain:
//! `PodSpec.subdomain` "if specified, the fully qualified Pod hostname will be
//! `<hostname>.<subdomain>.<pod namespace>.svc.<cluster domain>`. If not specified, the
//! pod will not have a domainname at all" — so `hostname -f` answers that name for a pod
//! with a subdomain and the hostname itself for one without, which is what a host with no
//! domain name reports.
//!
//! # What is PERFORMED, and what is not
//!
//! The program is installed into the container the way every other program the pod's
//! environment provides is ([`super::kubernetes_cluster_dns`] installs the resolver, and
//! [`super::kubernetes_pod_servers`] the servers): it answers out of the pod's own
//! record, reaches no host and opens no file, and a form of the invocation it does not
//! read is a command the session reports it could not run rather than one answered with
//! a different name. Nothing here SETS a hostname: the utility's own setting form (an
//! operand, or `-F`) is not performed, because a container of this emulator has no
//! kernel to set one in.

use ::service_common::posix_shell_session::{
    command_base_name, EnvironmentPrograms, ProgramFiles, ProgramOutcome,
};

use super::kubernetes_cluster_dns::{CLUSTER_DOMAIN, SERVICE_SUBDOMAIN};

/// The program a container runs to ask for its own hostname.
pub const HOSTNAME_COMMAND: &str = "hostname";

/// The variable the kubelet puts the pod's hostname in, which is the environment every
/// container of the pod runs with.
pub const HOSTNAME_VARIABLE: &str = "HOSTNAME";

/// The options this program reads: the short name and the fully qualified one, in both
/// the short and the long spellings the utility takes them in.
const SHORT_NAME_OPTIONS: [&str; 2] = ["-s", "--short"];
/// See [`SHORT_NAME_OPTIONS`].
const FULL_NAME_OPTIONS: [&str; 3] = ["-f", "--fqdn", "--long"];

/// The hostname ONE pod's containers report, and the domain it is qualified under.
///
/// Read off the pod's own record when its containers are started
/// ([`super::kubernetes_container_run`]), so every container of the pod reports the same
/// name and a later read of the pod reports the name its containers reported.
#[derive(Debug, Clone, Default)]
pub struct PodHostname {
    /// The pod's hostname: `spec.hostname`, or the pod's own name for a pod that states
    /// none.
    hostname: String,
    /// The fully qualified name, for a pod whose `spec.subdomain` gives it a domain name
    /// at all — `None` for a pod with no domain name, which reports its hostname for
    /// both forms.
    fully_qualified: Option<String>,
}

impl PodHostname {
    /// The hostname of the pod `pod_name` of `namespace`, as its spec states it.
    #[must_use]
    pub fn of(namespace: &str, pod_name: &str, spec: &::serde_json::Value) -> Self {
        let stated = |member: &str| {
            spec.get(member)
                .and_then(::serde_json::Value::as_str)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        };
        let hostname = stated("hostname").unwrap_or_else(|| pod_name.to_string());
        let fully_qualified = stated("subdomain").map(|subdomain| {
            format!("{hostname}.{subdomain}.{namespace}.{SERVICE_SUBDOMAIN}.{CLUSTER_DOMAIN}")
        });
        Self {
            hostname,
            fully_qualified,
        }
    }

    /// The environment variable the kubelet writes the hostname into, for the container's
    /// own environment.
    #[must_use]
    pub fn variable(&self) -> (String, String) {
        (HOSTNAME_VARIABLE.to_string(), self.hostname.clone())
    }

    /// The program a container of this pod asks its hostname with.
    #[must_use]
    pub fn programs(&self) -> Box<dyn EnvironmentPrograms> {
        Box::new(self.clone())
    }

    /// Whether a container of this pod runs the program `name`.
    #[must_use]
    pub fn performs(&self, name: &str) -> bool {
        command_base_name(name) == HOSTNAME_COMMAND
    }

    /// One invocation of the program: the hostname, the short name, or the fully
    /// qualified one.
    ///
    /// `None` for an invocation written in a form this program does not read — an option
    /// it does not read, and the form that SETS a name — which the session then reports
    /// as a command it could not run.
    fn reported(&self, arguments: &[String]) -> Option<ProgramOutcome> {
        let name = match arguments {
            [] => self.hostname.clone(),
            // "-s, --short: display the short host name", which is the name up to its
            // first dot — the hostname itself, since a pod's hostname carries none.
            [option] if SHORT_NAME_OPTIONS.contains(&option.as_str()) => self
                .hostname
                .split('.')
                .next()
                .unwrap_or(&self.hostname)
                .to_string(),
            // "-f, --fqdn, --long: display the FQDN", which a pod has only where its
            // subdomain gives it a domain name.
            [option] if FULL_NAME_OPTIONS.contains(&option.as_str()) => self
                .fully_qualified
                .clone()
                .unwrap_or_else(|| self.hostname.clone()),
            _ => return None,
        };
        Some(ProgramOutcome {
            status: 0,
            output: vec![name],
        })
    }
}

impl EnvironmentPrograms for PodHostname {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        _files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        match command_base_name(name) {
            HOSTNAME_COMMAND => self.reported(arguments),
            // Every other program is one this catalog does not provide.
            _ => None,
        }
    }
}
