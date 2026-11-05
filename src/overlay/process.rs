// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::logline;
use crate::overlay::argument::{Argument, PortForward, Proto};
use crate::overlay::{EasyTierMember, NatType, PeerQuery};
use crate::ports::Need;
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead, BufReader, Cursor};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::str::FromStr;
use std::sync::{Arc, LazyLock, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime};
use std::{env, fs};

/// Metadata describing the embedded EasyTier release: the executable names and
/// the compressed archive bytes, resolved at build time.
static BUNDLE: LazyLock<(&str, &str, &'static [u8])> = LazyLock::new(|| {
    (
        include_str!(env!("CONNECT_ET_ENTRY_CONF")).trim(),
        include_str!(env!("CONNECT_ET_CLI_CONF")).trim(),
        include_bytes!(env!("CONNECT_ET_ARCHIVE")),
    )
});

/// One factory per data directory; extracting the 7z twice would be wasteful.
static FACTORY: OnceLock<Mutex<Option<Arc<Factory>>>> = OnceLock::new();

struct Factory {
    core: PathBuf,
    cli: PathBuf,
    data_dir: PathBuf,
}
fn factory_for(data_dir: &Path) -> io::Result<Arc<Factory>> {
    let lock = FACTORY.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock();
    if let Some(existing) = guard.as_ref().filter(|f| f.data_dir == data_dir) {
        return Ok(existing.clone());
    }
    let built = Arc::new(extract(data_dir)?);
    *guard = Some(built.clone());
    Ok(built)
}

/// Ensures the EasyTier binaries are extracted and executable for `data_dir`,
/// so that spawning later cannot fail for filesystem reasons.
pub fn ensure(data_dir: &Path) -> io::Result<()> {
    factory_for(data_dir).map(drop)
}

fn extract(data_dir: &Path) -> io::Result<Factory> {
    let target = data_dir.join("embedded-easytier");
    fs::create_dir_all(&target)?;

    logline!(
        "Overlay",
        "Releasing easytier-core/cli into {}",
        target.display()
    );
    sevenz_rust2::decompress(Cursor::new(BUNDLE.2.to_vec()), &target)
        .map_err(|error| io::Error::other(error.to_string()))?;

    let core = target.join(BUNDLE.0);
    let cli = target.join(BUNDLE.1);

    #[cfg(target_family = "unix")]
    {
        use std::os::unix::fs::PermissionsExt;
        for binary in [&core, &cli] {
            let mut permissions = fs::metadata(binary)?.permissions();
            permissions.set_mode(permissions.mode() | 0o100);
            fs::set_permissions(binary, permissions)?;
        }
    }

    Ok(Factory {
        core,
        cli,
        data_dir: data_dir.to_path_buf(),
    })
}

/// A running `easytier-core` process with an RPC endpoint on the loopback.
pub struct EasyTier {
    process: Arc<Mutex<Child>>,
    rpc: u16,
    factory: Arc<Factory>,
}

pub fn create(data_dir: &Path, args: Vec<Argument>) -> io::Result<EasyTier> {
    let factory = factory_for(data_dir)?;

    let mut argv: Vec<OsString> = Vec::with_capacity(args.len() * 2);
    for argument in args {
        push_flag(&mut argv, &argument);
    }

    fs::metadata(&factory.core)?;

    let rpc = Need::OverlayRpc.claim();
    logline!(
        "Overlay",
        "Starting easytier-core, rpc={rpc}, args={argv:?}"
    );

    let mut command = Command::new(&factory.core);
    command
        .args(&argv)
        .arg("-r")
        .arg(rpc.to_string())
        .current_dir(env::temp_dir())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }

    let mut child = command.spawn()?;

    forward_lines(&mut child, |line| logline!("Overlay", "{line}"));

    let process = Arc::new(Mutex::new(child));
    let watcher = Arc::clone(&process);
    thread::spawn(move || watch_exit(watcher));

    Ok(EasyTier {
        process,
        rpc,
        factory,
    })
}

/// Polls the node's exit status and reports it once the process terminates.
/// Output lines are streamed live by `forward_lines`, so no buffer is kept
/// here: whoever consumes the log ring sees the latest lines in real time.
fn watch_exit(process: Arc<Mutex<Child>>) {
    let status = loop {
        match process.lock().try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(_) => break None,
        }
    };

    match status {
        Some(status) => logline!(
            "Overlay",
            "easytier-core exited: code={:?}, success={}",
            status.code(),
            status.success()
        ),
        None => logline!("Overlay", "easytier-core exited: status=[unknown]"),
    }
}

fn push_flag(argv: &mut Vec<OsString>, argument: &Argument) {
    let os = |value: String| -> OsString { value.into() };

    let mut emit = |flag: &'static str, value: Option<&OsStr>| {
        argv.push(flag.into());
        if let Some(value) = value {
            argv.push(value.to_owned());
        }
    };

    match argument {
        Argument::NoTun => emit("--no-tun", None),
        Argument::Compression(method) => emit("--compression", Some(&os(method.to_string()))),
        Argument::MultiThread => emit("--multi-thread", None),
        Argument::LatencyFirst => emit("--latency-first", None),
        Argument::EnableKcpProxy => emit("--enable-kcp-proxy", None),
        Argument::PublicServer(server) => emit("-p", Some(&os(server.to_string()))),
        Argument::NetworkName(name) => emit("--network-name", Some(&os(name.to_string()))),
        Argument::NetworkSecret(secret) => emit("--network-secret", Some(&os(secret.to_string()))),
        Argument::Listener { address, proto } => {
            emit("-l", Some(&os(format!("{}://{address}", proto.name()))))
        }
        Argument::PortForward(PortForward {
            local,
            remote,
            proto,
        }) => emit(
            "--port-forward",
            Some(&os(format!("{}://{local}/{remote}", proto.name()))),
        ),
        Argument::Dhcp => emit("-d", None),
        Argument::HostName(name) => emit("--hostname", Some(&os(name.to_string()))),
        Argument::IPv4(address) => emit("--ipv4", Some(&os(address.to_string()))),
        Argument::TcpWhitelist(port) => emit("--tcp-whitelist", Some(&os(port.to_string()))),
        Argument::UdpWhitelist(port) => emit("--udp-whitelist", Some(&os(port.to_string()))),
        Argument::P2POnly => emit("--p2p-only", None),
        Argument::NoListener => emit("--no-listener", None),
    }
}

/// Re-emits every line of the child's stdout and stderr into `handle`.
fn forward_lines<F>(child: &mut Child, handle: F)
where
    F: Fn(String) + Send + Sized + Clone + 'static,
{
    let stdout = child.stdout.take().expect("stdout piped");
    let stdout_handle = handle.clone();
    thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            stdout_handle(line);
        }
    });

    let stderr = child.stderr.take().expect("stderr piped");
    thread::spawn(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines().map_while(Result::ok) {
            handle(line);
        }
    });
}

impl EasyTier {
    pub fn is_alive(&self) -> bool {
        matches!(self.process.lock().try_wait(), Ok(None))
    }

    pub fn pid(&self) -> u32 {
        self.process.lock().id()
    }

    pub fn rpc(&self) -> u16 {
        self.rpc
    }

    pub fn cli(&self) -> &Path {
        &self.factory.cli
    }

    /// Queries the mesh membership through the EasyTier RPC.
    pub fn get_players(&self) -> Option<PeerQuery> {
        query_peers(self.rpc, &self.factory.cli)
    }

    /// Registers port-forwarding rules.
    ///
    /// `easytier-cli` drives a running node over its RPC endpoint, which is
    /// not answering until the node has come up. The endpoint is therefore
    /// polled first, then every rule is submitted once and the node is asked
    /// which rules it actually keeps; rules still missing after a second
    /// submission are reported as failed.
    pub fn add_port_forward(&self, forwards: &[PortForward]) -> Result<(), Vec<String>> {
        if !wait_for_rpc(self.rpc, &self.factory.cli) {
            logline!("Overlay", "easytier RPC did not answer in time");
            return Err(forwards.iter().map(describe).collect());
        }

        let mut pending: Vec<&PortForward> = forwards.iter().collect();
        for _ in 0..2 {
            let mut remaining = Vec::new();
            for forward in pending {
                if let Err(error) = self.submit(forward) {
                    logline!(
                        "Overlay",
                        "port-forward add failed for {}: {error}",
                        describe(forward)
                    );
                    remaining.push(forward);
                }
            }

            pending = match installed_forwards(self.rpc, &self.factory.cli) {
                Some(installed) => remaining
                    .into_iter()
                    .filter(|forward| {
                        let key = (forward.proto.clone(), forward.local, forward.remote);
                        !installed.contains_key(&key)
                    })
                    .collect(),
                None => remaining,
            };

            if pending.is_empty() {
                return Ok(());
            }
            thread::sleep(RPC_READY_POLL);
        }

        let failures: Vec<String> = pending.iter().map(|forward| describe(forward)).collect();
        logline!(
            "Overlay",
            "cannot install {} port-forwarding rule(s): {failures:?}",
            failures.len()
        );
        Err(failures)
    }

    /// Runs a single `easytier-cli port-forward add` and reports whether the
    /// node accepted the rule.
    fn submit(&self, forward: &PortForward) -> io::Result<()> {
        let mut child = self
            .start_cli()
            .args([
                "-p",
                &format!("127.0.0.1:{}", self.rpc),
                "port-forward",
                "add",
                forward.proto.name(),
                &forward.local.to_string(),
                &forward.remote.to_string(),
            ])
            .spawn()?;
        forward_lines(&mut child, |line| logline!("Overlay", "{line}"));
        let status = child.wait()?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "easytier-cli exited with {status:?}"
            )))
        }
    }

    fn start_cli(&self) -> Command {
        let mut command = Command::new(&self.factory.cli);
        command
            .current_dir(env::temp_dir())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        command
    }
}

/// How long the RPC endpoint is allowed to take before the first `add`.
const RPC_READY_GRACE: Duration = Duration::from_secs(10);
/// How often the RPC readiness and confirmation polls run.
const RPC_READY_POLL: Duration = Duration::from_millis(250);

/// Polls the node's RPC endpoint (via a `peer` query) until it answers.
fn wait_for_rpc(rpc: u16, cli: &Path) -> bool {
    let deadline = SystemTime::now() + RPC_READY_GRACE;
    while SystemTime::now() < deadline {
        if query_peers(rpc, cli).is_some() {
            return true;
        }
        thread::sleep(RPC_READY_POLL);
    }
    false
}

/// Queries a node's RPC endpoint for its peer table.
pub fn query_peers(rpc: u16, cli: &Path) -> Option<PeerQuery> {
    let stdout = Command::new(cli)
        .args(["-p", &format!("127.0.0.1:{rpc}"), "-o", "json", "peer"])
        .output()
        .ok()?
        .stdout;
    let stdout = String::from_utf8(stdout).ok()?;
    let root: serde_json::Value = serde_json::from_str(&stdout).ok()?;

    let mut members = Vec::new();
    for item in root.as_array()? {
        let object = item.as_object()?;
        let hostname = object.get("hostname")?.as_str()?.to_string();
        let address = Ipv4Addr::from_str(object.get("ipv4")?.as_str()?).ok();
        let is_local = object.get("cost")?.as_str()? == "Local";
        let nat = parse_nat(object.get("nat_type")?.as_str()?)?;
        let id = object.get("id").and_then(Value::as_str).map(str::to_string);
        let machine_id = object
            .get("machine_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        members.push(EasyTierMember {
            hostname,
            address,
            is_local,
            nat,
            id,
            machine_id,
        });
    }
    Some(PeerQuery {
        raw: stdout,
        members,
    })
}

/// Reads back the rules the node currently keeps.
fn installed_forwards(
    rpc: u16,
    cli: &Path,
) -> Option<HashMap<(Proto, SocketAddr, SocketAddr), ()>> {
    let stdout = Command::new(cli)
        .args([
            "-p",
            &format!("127.0.0.1:{rpc}"),
            "-o",
            "json",
            "port-forward",
            "list",
        ])
        .output()
        .ok()?
        .stdout;
    let root: serde_json::Value = serde_json::from_str(std::str::from_utf8(&stdout).ok()?).ok()?;

    let mut rules = HashMap::new();
    for cfg in root.get("cfgs")?.as_array()? {
        let object = cfg.as_object()?;
        let proto = match object.get("socket_type")?.as_u64()? {
            0 => Proto::Tcp,
            1 => Proto::Udp,
            _ => return None,
        };
        let local = parse_addr(object.get("bind_addr")?)?;
        let remote = parse_addr(object.get("dst_addr")?)?;
        rules.insert((proto, local, remote), ());
    }
    Some(rules)
}

/// Decodes EasyTier's serde form of a socket address.
fn parse_addr(value: &serde_json::Value) -> Option<SocketAddr> {
    let port = value.get("port")?.as_u64()? as u16;
    let ip = value.get("ip")?;
    if let Some(addr) = ip
        .get("Ipv4")
        .and_then(|v| v.get("addr"))
        .and_then(|v| v.as_u64())
    {
        let bytes = (addr as u32).to_be_bytes();
        return Some(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3]),
            port,
        )));
    }
    let ipv6 = ip.get("Ipv6")?;
    let parts: [u32; 4] = [
        ipv6.get("part1")?.as_u64()? as u32,
        ipv6.get("part2")?.as_u64()? as u32,
        ipv6.get("part3")?.as_u64()? as u32,
        ipv6.get("part4")?.as_u64()? as u32,
    ];
    let mut bytes = [0u8; 16];
    for (i, part) in parts.iter().enumerate() {
        bytes[i * 4..i * 4 + 4].copy_from_slice(&part.to_be_bytes());
    }
    Some(SocketAddr::V6(SocketAddrV6::new(
        Ipv6Addr::from(bytes),
        port,
        0,
        0,
    )))
}

fn describe(forward: &PortForward) -> String {
    format!(
        "{} {} -> {}",
        forward.proto.name(),
        forward.local,
        forward.remote
    )
}

fn parse_nat(value: &str) -> Option<NatType> {
    Some(match value {
        "Unknown" => NatType::Unknown,
        "OpenInternet" => NatType::OpenInternet,
        "NoPat" => NatType::NoPAT,
        "FullCone" => NatType::FullCone,
        "Restricted" => NatType::Restricted,
        "PortRestricted" => NatType::PortRestricted,
        "Symmetric" => NatType::Symmetric,
        "SymUdpFirewall" => NatType::SymmetricUdpWall,
        "SymmetricEasyInc" => NatType::SymmetricEasyIncrease,
        "SymmetricEasyDec" => NatType::SymmetricEasyDecrease,
        _ => return None,
    })
}

impl Drop for EasyTier {
    fn drop(&mut self) {
        logline!("Overlay", "Killing easytier-core.");
        let _ = self.process.lock().kill();
    }
}
