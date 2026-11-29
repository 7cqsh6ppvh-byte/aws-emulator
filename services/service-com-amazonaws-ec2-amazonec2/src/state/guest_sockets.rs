// SPDX-License-Identifier: CC0-1.0

//! The SOCKETS one instance's guest is LISTENING on, and the program it reports them with.
//!
//! # Why a guest needs this
//!
//! "Which ports is this host listening on" is the question every check about a machine's
//! exposure asks from INSIDE it: a security group says what the network would admit, and only
//! the host says what is actually there to be reached. The two are independent — a Linux image
//! ships its SSH daemon enabled, so the daemon is listening on port 22 of a machine no security
//! group lets anything reach port 22 of — and a client that cannot read the second half has no
//! way to tell "nothing is listening" from "nothing may connect".
//!
//! # What is real here
//!
//! Every row comes off the machine's own state:
//!
//! * the SSH daemon of the image ([`SSH_DAEMON`]), which every Linux AMI ships and enables, so
//!   it is listening from the moment the init system of that machine has come up;
//! * one row per server the guest's own program installed and started
//!   ([`super::guest_services::GuestRuntime::listening`]) — the port that server listens on, and
//!   the program serving it;
//! * the StatsD listener of a running CloudWatch agent, for a machine whose agent was configured
//!   with one ([`super::guest_cloudwatch_agent`]) — the same listener the table the kernel
//!   publishes reports.
//!
//! Nothing is reported for a port nothing of the guest listens on, and the process ids the
//! report carries are DERIVED from the machine and the program rather than taken from a request,
//! the way every other process id of a guest is ([`super::guest_console`]): the same machine
//! reports the same id for the same daemon, and two machines report different ones.
//!
//! The program is a program OF THE GUEST, performed by the same bounded, in-process shell session
//! the guest's own boot script runs in ([`super::guest_console`]): it opens no socket, starts no
//! process and reaches no path of the host. WHICH sockets one invocation reports is what its
//! options and the FILTER its operands state select ([`SocketTerm`]), and an invocation asking for
//! something this guest reports nothing of answers as a command that could not be run.

use ::service_common::posix_shell_session::{
    EnvironmentPrograms, ProgramFiles, ProgramInvocation, ProgramOutcome, ProgramStreams,
};

use super::guest_console::GuestMachine;
use super::guest_services::GuestRuntime;

/// The program a guest reports its own sockets with: "ss — another utility to investigate
/// sockets", the one the current Linux distributions ship.
pub const SOCKET_PROGRAM: &str = "ss";

/// The SSH daemon every Linux image this emulator's machines boot ships, enabled, so that the
/// machine can be reached the moment its init system has come up.
pub const SSH_DAEMON: &str = "sshd";

/// The port it listens on, which is the port of the protocol it serves.
pub const SSH_PORT: i32 = 22;

/// The address a daemon of these machines listens on: every interface of the machine, which is
/// what a listener that was given no address to bind takes.
const EVERY_ADDRESS: &str = "0.0.0.0";

/// The peer of a LISTENING socket, as the report writes one: no peer at all, on no port.
const NO_PEER: &str = "0.0.0.0:*";

/// The queue a listening socket reports as its SEND queue, which for one is the backlog it was
/// opened with — the length a daemon of these machines asks for.
const LISTEN_BACKLOG: &str = "128";

/// What a socket nothing has queued on it reports, which is every socket of a machine nothing
/// has connected to.
const NOTHING_QUEUED: &str = "0";

/// The state a listening TCP socket is in, and the one a datagram socket that is not connected
/// to a peer is in — the two states the report writes for a socket something is listening on.
const LISTEN_STATE: &str = "LISTEN";
const UNCONNECTED_STATE: &str = "UNCONN";

/// The descriptor a daemon's listening socket is open on: the first one left after the three
/// standard streams, which is the descriptor such a socket is reported on.
const LISTENING_DESCRIPTOR: u32 = 3;

/// The names `/etc/services` holds for the ports a guest of this emulator listens on, which is
/// what the report writes for a port when the invocation did not ask for numbers: the secure
/// shell, and the two the hypertext protocol is served on.
const SERVICE_NAMES: &[(i32, &str)] = &[(SSH_PORT, "ssh"), (80, "http"), (443, "https")];

/// The status a program of this guest exits with when it did what it was asked.
const SUCCESS: i32 = 0;

/// Which family of sockets a row is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SocketFamily {
    /// A stream socket, which a daemon LISTENS on.
    Tcp,
    /// A datagram socket, which has no connection to be in.
    Udp,
}

impl SocketFamily {
    /// The word the report writes this family's own column with.
    fn written(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
        }
    }

    /// The state a socket of this family that something is listening on is in.
    fn state(self) -> &'static str {
        match self {
            Self::Tcp => LISTEN_STATE,
            Self::Udp => UNCONNECTED_STATE,
        }
    }
}

/// ONE socket of a guest something is listening on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestSocket {
    /// Which family it is of.
    pub family: SocketFamily,
    /// The address it is open on.
    pub address: String,
    /// The port it is open on.
    pub port: i32,
    /// The program listening on it, which is what the report names the process by.
    pub program: String,
}

/// The sockets the guest in `runtime` is listening on, in the order the report writes them: by
/// family, and by port inside it.
///
/// The ONE listing of them, so the program that reports the machine's sockets and anything else
/// that asks what it listens on read one machine rather than two notions of it.
#[must_use]
pub fn listening_sockets(runtime: &GuestRuntime) -> Vec<GuestSocket> {
    let mut sockets: Vec<GuestSocket> = Vec::new();
    // The daemon of the image, which is listening because the image ships its unit enabled —
    // unless a program of this guest has stopped that unit
    // ([`super::guest_services::GuestRuntime::stopped`]).
    if !runtime.stopped.contains(SSH_DAEMON) {
        sockets.push(GuestSocket {
            family: SocketFamily::Tcp,
            address: EVERY_ADDRESS.to_string(),
            port: SSH_PORT,
            program: SSH_DAEMON.to_string(),
        });
    }
    for server in runtime.listening.values() {
        if server.port == SSH_PORT {
            continue;
        }
        sockets.push(GuestSocket {
            family: SocketFamily::Tcp,
            address: EVERY_ADDRESS.to_string(),
            port: server.port,
            program: server.program.clone(),
        });
    }
    if let Some((address, port)) = runtime.cloudwatch_agent.statsd_listener() {
        sockets.push(GuestSocket {
            family: SocketFamily::Udp,
            address: address.to_string(),
            port: i32::from(port),
            program: super::guest_cloudwatch_agent::AGENT_PACKAGE.to_string(),
        });
    }
    sockets.sort_by_key(|socket| (socket.family, socket.port));
    sockets
}

/// The programs the guest of `machine` reports its sockets with, reading what `services` holds
/// at the instant the program runs.
#[must_use]
pub fn socket_programs(
    machine: &GuestMachine,
    services: &super::guest_services::GuestServices,
) -> Box<dyn EnvironmentPrograms> {
    Box::new(SocketPrograms {
        instance_id: machine.instance_id.clone(),
        services: services.clone(),
    })
}

/// The socket programs of one machine's guest.
///
/// Holds the machine's id and the services it is running — no store guard, no engine and no host
/// handle is reachable from a program.
#[derive(Debug)]
struct SocketPrograms {
    /// The machine whose sockets these programs report, which the process ids are derived from.
    instance_id: String,
    /// The services of that machine, read when the program runs: a socket a command of this
    /// same session opened is one the next command reports.
    services: super::guest_services::GuestServices,
}

impl EnvironmentPrograms for SocketPrograms {
    /// `ss` writes one row per socket of this machine the invocation selected.
    ///
    /// A program named by its absolute path is the same program, as a shell resolving a name on
    /// `PATH` finds. An invocation carrying an option this guest does not read, or a filter term
    /// it does not evaluate, answers `None`.
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        let _ = files;
        if name.rsplit('/').next().unwrap_or(name) != SOCKET_PROGRAM {
            return None;
        }
        let report = Report::read(arguments)?;
        let listening = listening_sockets(&self.services.taken());
        Some(ProgramOutcome {
            status: SUCCESS,
            output: report.written(&listening, &self.instance_id),
        })
    }

    /// The form the session asks, answered on standard output alone: every invocation this guest
    /// performs is one it has an answer for, so none of them writes a diagnostic.
    fn run_invocation(
        &self,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramStreams> {
        self.run(invocation.name, invocation.arguments, files)
            .map(|outcome| ProgramStreams {
                status: outcome.status,
                output: outcome.output,
                errors: Vec::new(),
            })
    }
}

/// What one `ss` invocation asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Report {
    /// `-l`/`--listening`: "display only listening sockets".
    listening: bool,
    /// `-a`/`--all`: "display both listening and non-listening sockets".
    all: bool,
    /// `-t`/`--tcp` and `-u`/`--udp`: which families are reported, beside the families this
    /// machine holds no socket of ([`Self::unheld_family`]). An invocation naming none reports
    /// every family, which is what one naming no family asks for.
    tcp: bool,
    udp: bool,
    /// Whether it named a family this emulator's machines hold no socket of: the RAW sockets
    /// (`-w`/`--raw`) and the LOCAL ones (`-x`/`--unix`), which nothing of these guests opens.
    /// It is a family NAMED, so it decides what the report spans even though it adds no row.
    unheld_family: bool,
    /// `-4`/`--ipv4` and `-6`/`--ipv6`: which address families are reported.
    ipv4: bool,
    ipv6: bool,
    /// `-n`/`--numeric`: "do not try to resolve service names".
    numeric: bool,
    /// `-p`/`--processes`: "show process using socket".
    processes: bool,
    /// `-H`/`--no-header`: "suppress header line".
    header: bool,
    /// The FILTER the invocation's operands state, which narrows the sockets reported to the
    /// ones every one of its terms holds for ([`SocketTerm`]). Empty for an invocation that
    /// states none.
    terms: Vec<SocketTerm>,
}

/// ONE term of the filter an `ss` invocation's operands state: "ss … FILTER := [ state STATE-FILTER ]
/// [ EXPRESSION ]".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SocketTerm {
    /// `sport = :PORT`: the socket's own port, which for a listening socket is the port it
    /// listens on.
    SourcePort(i32),
    /// `dport = :PORT`: the PEER's port, which a listening socket has none of — so no listening
    /// socket is one such a term holds for.
    DestinationPort(i32),
}

/// The words a filter term compares with, which is the one comparison this guest evaluates:
/// "the operators … `=`, `==`, `eq`".
const EQUAL_OPERATORS: &[&str] = &["=", "==", "eq"];

/// The words that join two terms into one the report selects by both of them: a filter is read
/// as the conjunction of its terms.
const CONJUNCTION_WORDS: &[&str] = &["and", "&&"];

/// The word a filter names the socket STATES it selects with ("state STATE-FILTER"), and the
/// two states this guest selects by: the sockets something is LISTENING on, and every socket of
/// the machine.
const STATE_WORD: &str = "state";
const LISTENING_STATE_WORD: &str = "listening";
const EVERY_STATE_WORD: &str = "all";

impl Report {
    /// What `arguments` ask for, or `None` for an invocation this guest reports nothing of.
    fn read(arguments: &[String]) -> Option<Self> {
        let mut report = Self {
            listening: false,
            all: false,
            tcp: false,
            udp: false,
            unheld_family: false,
            ipv4: false,
            ipv6: false,
            numeric: false,
            processes: false,
            header: true,
            terms: Vec::new(),
        };
        let mut operands: Vec<&str> = Vec::new();
        for word in arguments {
            if let Some(name) = word.strip_prefix("--") {
                match name {
                    "listening" => report.listening = true,
                    "all" => report.all = true,
                    "tcp" => report.tcp = true,
                    "udp" => report.udp = true,
                    "raw" | "unix" => report.unheld_family = true,
                    "ipv4" => report.ipv4 = true,
                    "ipv6" => report.ipv6 = true,
                    "numeric" => report.numeric = true,
                    "processes" => report.processes = true,
                    "no-header" => report.header = false,
                    // "-O, --oneline  Print each socket's data on a single line", which is the
                    // one line each of these rows is written on anyway.
                    "oneline" => {}
                    _ => return None,
                }
                continue;
            }
            let Some(letters) = word.strip_prefix('-').filter(|rest| !rest.is_empty()) else {
                // Every operand is part of the FILTER the invocation states, read below.
                operands.push(word.as_str());
                continue;
            };
            for letter in letters.chars() {
                match letter {
                    'l' => report.listening = true,
                    'a' => report.all = true,
                    't' => report.tcp = true,
                    'u' => report.udp = true,
                    'w' | 'x' => report.unheld_family = true,
                    '4' => report.ipv4 = true,
                    '6' => report.ipv6 = true,
                    'n' => report.numeric = true,
                    'p' => report.processes = true,
                    'H' => report.header = false,
                    'O' => {}
                    _ => return None,
                }
            }
        }
        report.read_filter(&operands)?;
        Some(report)
    }

    /// Read the FILTER `operands` state into this report, or `None` for one this guest does not
    /// evaluate.
    ///
    /// The operands are the words of one expression however the command line broke them up — a
    /// quoted expression arrives as one word and an unquoted one as several — so they are read
    /// as the words of that expression, with its parentheses taken as the grouping they are.
    /// What this guest evaluates is the CONJUNCTION of its terms: the state the sockets are in,
    /// and the ports they are open on. A disjunction, a comparison other than equality and any
    /// other key are forms it does not evaluate.
    fn read_filter(&mut self, operands: &[&str]) -> Option<()> {
        let written = operands.join(" ").replace('(', " ( ").replace(')', " ) ");
        let mut words = written.split_whitespace().peekable();
        while let Some(word) = words.next() {
            if word == "(" || word == ")" || CONJUNCTION_WORDS.contains(&word) {
                continue;
            }
            if word == STATE_WORD {
                match words.next()? {
                    LISTENING_STATE_WORD => self.listening = true,
                    EVERY_STATE_WORD => self.all = true,
                    // Every other state is one no socket of this machine is in — nothing has
                    // connected to it — which is a state filter this guest does not select by
                    // rather than one it answers nothing for.
                    _ => return None,
                }
                continue;
            }
            let source = match word {
                "sport" => true,
                "dport" => false,
                _ => return None,
            };
            if !EQUAL_OPERATORS.contains(&words.next()?) {
                return None;
            }
            let port = port_named(words.next()?)?;
            self.terms.push(if source {
                SocketTerm::SourcePort(port)
            } else {
                SocketTerm::DestinationPort(port)
            });
        }
        Some(())
    }

    /// Whether this report carries the family column: the utility writes it when the report
    /// spans more than one family, and leaves it out when the invocation named exactly one.
    fn names_family(&self) -> bool {
        self.families() != 1
    }

    /// How many families the invocation NAMED, and `0` for one that named none — which spans
    /// every family there is.
    fn families(&self) -> usize {
        usize::from(self.tcp) + usize::from(self.udp) + usize::from(self.unheld_family)
    }

    /// Whether the report spans `family`: the ones the invocation named, and every one of them
    /// for an invocation that named none.
    fn spans(&self, family: SocketFamily) -> bool {
        if self.families() == 0 {
            return true;
        }
        match family {
            SocketFamily::Tcp => self.tcp,
            SocketFamily::Udp => self.udp,
        }
    }

    /// Whether `socket` is one of the sockets this report selects.
    fn selects(&self, socket: &GuestSocket) -> bool {
        // A listening socket is reported by an invocation asking for the listening ones, and by
        // one asking for all of them; one asking for neither reports the CONNECTED sockets, of
        // which a machine nothing has connected to has none.
        if !self.listening && !self.all {
            return false;
        }
        if !self.spans(socket.family) {
            return false;
        }
        // Every term of the filter has to hold: a filter is read as the conjunction of its
        // terms. A listening socket has no PEER, so a term about the peer's port holds for
        // none of them.
        if !self.terms.iter().all(|term| match term {
            SocketTerm::SourcePort(port) => *port == socket.port,
            SocketTerm::DestinationPort(_) => false,
        }) {
            return false;
        }
        // Every socket of these machines is an IPv4 socket, so an invocation asking for the
        // IPv6 ones alone selects none.
        !(self.ipv6 && !self.ipv4)
    }

    /// The lines this report writes about `sockets` of the machine `instance_id` names.
    fn written(&self, sockets: &[GuestSocket], instance_id: &str) -> Vec<String> {
        let mut columns: Vec<&str> = Vec::new();
        if self.names_family() {
            columns.push("Netid");
        }
        columns.extend_from_slice(&[
            "State",
            "Recv-Q",
            "Send-Q",
            "Local Address:Port",
            "Peer Address:Port",
        ]);
        if self.processes {
            columns.push("Process");
        }
        let mut rows: Vec<Vec<String>> = Vec::new();
        for socket in sockets.iter().filter(|socket| self.selects(socket)) {
            let mut row: Vec<String> = Vec::new();
            if self.names_family() {
                row.push(socket.family.written().to_string());
            }
            let queued = match socket.family {
                SocketFamily::Tcp => LISTEN_BACKLOG,
                SocketFamily::Udp => NOTHING_QUEUED,
            };
            row.push(socket.family.state().to_string());
            row.push(NOTHING_QUEUED.to_string());
            row.push(queued.to_string());
            row.push(format!(
                "{}:{}",
                socket.address,
                self.port_written(socket.port)
            ));
            row.push(NO_PEER.to_string());
            if self.processes {
                row.push(format!(
                    "users:((\"{}\",pid={},fd={LISTENING_DESCRIPTOR}))",
                    socket.program,
                    service_pid(instance_id, &socket.program)
                ));
            }
            rows.push(row);
        }
        laid_out(&columns, &rows, self.header)
    }

    /// The port as this report writes it: its number, or the name `/etc/services` holds for it
    /// for an invocation that did not ask for numbers ([`SERVICE_NAMES`]).
    fn port_written(&self, port: i32) -> String {
        if self.numeric {
            return port.to_string();
        }
        SERVICE_NAMES
            .iter()
            .find(|(numbered, _)| *numbered == port)
            .map_or_else(|| port.to_string(), |(_, name)| (*name).to_string())
    }
}

/// The port `written` names, as a filter term names one: ":PORT" by its number, or by the name
/// `/etc/services` holds for it ([`SERVICE_NAMES`]) — and `None` for a port named by neither.
fn port_named(written: &str) -> Option<i32> {
    let named = written.trim().trim_start_matches(':');
    if let Ok(port) = named.parse::<i32>() {
        return Some(port);
    }
    SERVICE_NAMES
        .iter()
        .find(|(_, name)| *name == named)
        .map(|(port, _)| *port)
}

/// `rows` laid out under `columns`, each column as wide as the widest value in it and one space
/// apart — the way the utility lays its own columns out — with the header line written unless
/// the invocation suppressed it.
fn laid_out(columns: &[&str], rows: &[Vec<String>], header: bool) -> Vec<String> {
    let widths: Vec<usize> = columns
        .iter()
        .enumerate()
        .map(|(at, column)| {
            rows.iter()
                .filter_map(|row| row.get(at))
                .map(String::len)
                .chain([column.len()])
                .max()
                .unwrap_or_default()
        })
        .collect();
    let line = |cells: &[String]| {
        let written: String = cells
            .iter()
            .enumerate()
            .map(|(at, cell)| format!("{cell:<width$} ", width = widths.get(at).copied().unwrap_or_default()))
            .collect();
        written.trim_end().to_string()
    };
    let mut written: Vec<String> = Vec::new();
    if header {
        let head: Vec<String> = columns.iter().map(|column| (*column).to_string()).collect();
        written.push(line(&head));
    }
    written.extend(rows.iter().map(|row| line(row)));
    written
}

/// The process id `program` runs as on the machine `instance_id` names, derived by the one
/// derivation of a guest's process ids this crate has
/// ([`super::guest_console::guest_process_id`]): the same machine reports the same id for the
/// same daemon, and two machines report different ones.
fn service_pid(instance_id: &str, program: &str) -> u32 {
    super::guest_console::guest_process_id(&[instance_id, program])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `asked` as the argument vector a command line hands this program.
    fn words(asked: &[&str]) -> Vec<String> {
        asked.iter().map(|word| (*word).to_string()).collect()
    }

    /// A guest running nothing of its own, which is every machine the moment its init system has
    /// come up.
    fn bare() -> GuestRuntime {
        GuestRuntime::default()
    }

    /// RULE: the machine reports the socket of the daemon its image ships enabled, whatever it is
    /// running of its own, and stops reporting it once a program of the guest stopped that unit.
    #[test]
    fn the_image_daemons_socket_is_reported() {
        let sockets = listening_sockets(&bare());
        assert_eq!(
            sockets,
            vec![GuestSocket {
                family: SocketFamily::Tcp,
                address: EVERY_ADDRESS.to_string(),
                port: SSH_PORT,
                program: SSH_DAEMON.to_string(),
            }],
            "expected the image's own daemon among the machine's sockets, got {sockets:?}"
        );
        let mut stopped = bare();
        stopped.stopped.insert(SSH_DAEMON.to_string());
        let sockets = listening_sockets(&stopped);
        assert!(
            sockets.is_empty(),
            "expected no socket for a daemon something stopped, got {sockets:?}"
        );
    }

    /// RULE: which rows the report carries is what the invocation selected, and the columns are
    /// the ones it asked for.
    #[test]
    fn the_report_is_what_the_invocation_selected() {
        let sockets = listening_sockets(&bare());
        // (case, the words, whether the daemon's row is written, whether its process is named)
        let rows: [(&str, &[&str], bool, bool); 9] = [
            ("the listening TCP sockets", &["-ltn"], true, false),
            ("with the processes named", &["-ltnp"], true, true),
            ("every socket", &["-an"], true, false),
            ("the long option spellings", &["--listening", "--tcp", "--numeric"], true, false),
            ("the listening UDP sockets alone", &["-lun"], false, false),
            ("the IPv6 sockets alone", &["-ltn6"], false, false),
            ("the connected sockets", &["-tn"], false, false),
            // A family this machine holds no socket of adds no row and takes none away.
            ("every family a probe names at once", &["-tulwn", "-l"], true, false),
            ("the local sockets alone", &["-xln"], false, false),
        ];
        for (case, asked, carries, names_process) in rows {
            let report = Report::read(&words(asked))
                .unwrap_or_else(|| panic!("case {case:?}: the guest must perform it"));
            let written = report.written(&sockets, "i-0123456789abcdef0");
            let found = written
                .iter()
                .any(|line| line.contains(&format!("{EVERY_ADDRESS}:{SSH_PORT}")));
            assert_eq!(
                found, carries,
                "case {case:?}: expected the daemon's row == {carries}, got {written:?}"
            );
            let named = written.iter().any(|line| line.contains("pid="));
            assert_eq!(
                named, names_process,
                "case {case:?}: expected the process named == {names_process}, got {written:?}"
            );
        }
    }

    /// RULE: the header is written unless the invocation suppressed it, and the family column
    /// only where the report spans more than one family.
    #[test]
    fn the_header_and_the_family_column_follow_the_invocation() {
        let sockets = listening_sockets(&bare());
        let one_family = Report::read(&words(&["-ltn"])).expect("the guest performs it");
        let written = one_family.written(&sockets, "i-0123456789abcdef0");
        assert!(
            written
                .first()
                .is_some_and(|head| head.starts_with("State") && !head.contains("Netid")),
            "expected the header without the family column, got {written:?}"
        );
        let both = Report::read(&words(&["-lan"])).expect("the guest performs it");
        let written = both.written(&sockets, "i-0123456789abcdef0");
        assert!(
            written.first().is_some_and(|head| head.starts_with("Netid")),
            "expected the family column where the report spans both, got {written:?}"
        );
        let quiet = Report::read(&words(&["-ltnH"])).expect("the guest performs it");
        let written = quiet.written(&sockets, "i-0123456789abcdef0");
        assert!(
            written
                .first()
                .is_some_and(|row| row.starts_with(LISTEN_STATE)),
            "expected no header line at all, got {written:?}"
        );
    }

    /// RULE: a port the invocation did not ask the number of is written as the name
    /// `/etc/services` holds for it.
    #[test]
    fn a_port_is_written_as_its_service_name_unless_numbers_were_asked_for() {
        let sockets = listening_sockets(&bare());
        let named = Report::read(&words(&["-lt"])).expect("the guest performs it");
        let written = named.written(&sockets, "i-0123456789abcdef0").join("\n");
        assert!(
            written.contains(&format!("{EVERY_ADDRESS}:ssh")),
            "expected the service name of the port, got {written:?}"
        );
    }

    /// RULE: the process id of a daemon is the machine's own: stable for one machine, and
    /// different on another.
    #[test]
    fn the_process_id_is_derived_from_the_machine() {
        let one = service_pid("i-0123456789abcdef0", SSH_DAEMON);
        assert_eq!(
            one,
            service_pid("i-0123456789abcdef0", SSH_DAEMON),
            "expected the same id for the same machine and daemon"
        );
        assert_ne!(
            one,
            service_pid("i-00000000000000001", SSH_DAEMON),
            "expected another machine's daemon to run as another id"
        );
        assert!(
            one >= 1_000,
            "expected an id above the ones the init system holds, got {one}"
        );
    }

    /// RULE: an invocation this guest reports nothing of is performed by nothing.
    #[test]
    fn an_invocation_it_reports_nothing_of_is_performed_by_nothing() {
        // (case, the words it carried)
        let rows: [(&str, &[&str]); 5] = [
            ("an option it does not read", &["-e"]),
            ("a long option it does not read", &["--summary"]),
            ("a filter key it does not evaluate", &["-ltn", "src", "=", "10.0.0.1"]),
            ("a comparison it does not evaluate", &["-ltn", "sport", ">", ":22"]),
            ("a state no socket of the machine is in", &["-tn", "state", "established"]),
        ];
        for (case, asked) in rows {
            let answered = Report::read(&words(asked));
            assert!(
                answered.is_none(),
                "case {case:?}: expected nothing to be performed of it, got {answered:?}"
            );
        }
    }

    /// RULE: a filter the invocation states narrows the report to the sockets every one of its
    /// terms holds for — however the command line broke that expression into words.
    #[test]
    fn a_filter_narrows_the_report_to_the_sockets_it_holds_for() {
        let sockets = listening_sockets(&bare());
        // (case, the words, whether the daemon's row is written)
        let rows: [(&str, &[&str], bool); 6] = [
            (
                "the port it listens on, written as one word",
                &["-ltn", "( sport = :22 )"],
                true,
            ),
            (
                "the same expression as several words",
                &["-ltn", "sport", "=", ":22"],
                true,
            ),
            (
                "the port named by its service name",
                &["-ltn", "sport", "eq", ":ssh"],
                true,
            ),
            ("another port", &["-ltn", "( sport = :8080 )"], false),
            (
                "a term about the peer, which a listening socket has none of",
                &["-ltn", "( dport = :22 )"],
                false,
            ),
            (
                "the state filter that asks for the listening sockets",
                &["-tn", "state", "listening"],
                true,
            ),
        ];
        for (case, asked, carries) in rows {
            let report = Report::read(&words(asked))
                .unwrap_or_else(|| panic!("case {case:?}: the guest must perform it"));
            let written = report.written(&sockets, "i-0123456789abcdef0");
            let found = written
                .iter()
                .any(|line| line.contains(&format!("{EVERY_ADDRESS}:{SSH_PORT}")));
            assert_eq!(
                found, carries,
                "case {case:?}: expected the daemon's row == {carries}, got {written:?}"
            );
        }
    }
}
