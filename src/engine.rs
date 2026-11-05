// Conic Nexus
// Copyright 2022-2026 ConicMC developers. All rights reserved.
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::command::Command;
use crate::flows;
use crate::notice::Notice;
use crate::room::Room;
use crate::session::{Session, SessionError, SessionStateId};
use crate::snapshot::Snapshot;
use crate::wire::handlers;
use crate::wire::server::ScaffoldServer;
use crate::{ErrorCode, logline};
use parking_lot::Mutex;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::JoinHandle;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// How many events may wait in the queue before newer ones are dropped.
pub const EVENT_QUEUE_CAPACITY: usize = 256;

/// Settable, process-wide options applied before a session starts.
#[derive(Debug, Clone)]
pub struct ContextConfig {
    pub public_nodes: Vec<String>,
    pub data_dir: PathBuf,
    pub motd: Option<String>,
}

impl Default for ContextConfig {
    fn default() -> Self {
        ContextConfig {
            public_nodes: Vec::new(),
            data_dir: std::env::temp_dir().join("conic-nexus"),
            motd: None,
        }
    }
}

/// Cloneable handle through which flows observe and mutate the session.
#[derive(Clone)]
pub struct Emitter {
    session: Arc<Mutex<Session>>,
    tx: SyncSender<Notice>,
    next_seq: Arc<AtomicU64>,
    dropped: Arc<AtomicU64>,
    shutdown: Arc<AtomicBool>,
    config: Arc<Mutex<ContextConfig>>,
    scaffolding_port: Arc<AtomicU16>,
}

impl Emitter {
    pub fn emit(&self, notice: Notice) {
        self.next_seq.fetch_add(1, Ordering::Relaxed);
        match self.tx.try_send(notice) {
            Ok(()) => {}
            Err(mpsc::TrySendError::Full(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
            Err(mpsc::TrySendError::Disconnected(_)) => {}
        }
    }

    pub fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }

    pub fn dropped_count(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn next_sequence(&self) -> u64 {
        self.next_seq.load(Ordering::Relaxed)
    }

    pub fn scaffolding_port(&self) -> u16 {
        self.scaffolding_port.load(Ordering::Acquire)
    }

    pub fn set_scaffolding_port(&self, port: u16) {
        self.scaffolding_port.store(port, Ordering::Release);
    }

    pub fn can_capture(&self, token: u64) -> bool {
        self.session.lock().can_capture(token)
    }

    pub fn config(&self) -> ContextConfig {
        self.config.lock().clone()
    }

    pub fn session(&self) -> &Arc<Mutex<Session>> {
        &self.session
    }

    /// Applies a shared mutation and announces the new version.
    pub fn commit_shared(&self, f: impl FnOnce(&mut Session)) {
        let (state, version) = {
            let mut session = self.session.lock();
            f(&mut session);
            let version = session.commit_shared();
            (session.state, version)
        };
        self.emit(Notice::StateChanged { state, version });
    }

    pub fn set_exception(&self, token: u64, error: SessionError) -> bool {
        self.mutate(token, |session| {
            session.state = SessionStateId::Exception;
            session.error = Some(error);
        })
    }
    /// Moves the session to a new state, bumping the version, and emits the
    /// change. Returns the new version, or `None` if the flow lost capture.
    pub fn transition(
        &self,
        token: u64,
        f: impl FnOnce(&mut Session) -> SessionStateId,
    ) -> Option<u64> {
        let (state, version) = {
            let mut session = self.session.lock();
            if !session.can_capture(token) {
                return None;
            }
            let state = f(&mut session);
            session.state = state;
            debug_assert!(
                session.check_invariants(),
                "transition landed in {state:?} with invalid fields"
            );
            let version = session.commit();
            (state, version)
        };
        self.emit(Notice::StateChanged { state, version });
        Some(version)
    }

    /// Exclusive mutation that preserves capture for the caller's token.
    pub fn mutate(&self, token: u64, f: impl FnOnce(&mut Session)) -> bool {
        let (state, version) = {
            let mut session = self.session.lock();
            if !session.can_capture(token) {
                return false;
            }
            f(&mut session);
            debug_assert!(
                session.check_invariants(),
                "mutation left state {:?} with invalid fields",
                session.state
            );
            let version = session.commit();
            (session.state, version)
        };
        self.emit(Notice::StateChanged { state, version });
        true
    }

    /// Shared mutation that does not revoke outstanding tokens.
    pub fn mutate_shared(&self, token: u64, f: impl FnOnce(&mut Session)) -> bool {
        let (state, version) = {
            let mut session = self.session.lock();
            if !session.can_capture(token) {
                return false;
            }
            f(&mut session);
            let version = session.commit_shared();
            (session.state, version)
        };
        self.emit(Notice::StateChanged { state, version });
        true
    }

    pub fn reset_to_waiting(&self) -> bool {
        let changed = self.reset_to_waiting_quietly();
        if changed {
            let (state, version) = {
                let session = self.session.lock();
                (session.state, session.version())
            };
            self.emit(Notice::StateChanged { state, version });
        }
        changed
    }

    pub fn reset_to_waiting_quietly(&self) -> bool {
        let mut session = self.session.lock();
        if session.state == SessionStateId::Waiting {
            return false;
        }
        session.reset_to_waiting();
        true
    }
}

/// Owns the worker runtime, the scaffolding server, and the event queue.
pub struct ConicContext {
    _runtime: Arc<Runtime>,
    command_tx: UnboundedSender<Command>,
    emitter: Emitter,
    events_rx: Mutex<Receiver<Notice>>,
    runtime_thread: Mutex<Option<JoinHandle<()>>>,
    server_handle: ScaffoldServer,
}

impl ConicContext {
    pub fn create(config: ContextConfig) -> io::Result<Arc<ConicContext>> {
        crate::overlay::process::ensure(&config.data_dir)?;

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("conic-nexus-worker")
            .build()?;

        let (command_tx, command_rx) = tokio::sync::mpsc::unbounded_channel::<Command>();
        let (events_tx, events_rx) = mpsc::sync_channel::<Notice>(EVENT_QUEUE_CAPACITY);

        let emitter = Emitter {
            session: Arc::new(Mutex::new(Session::waiting())),
            tx: events_tx,
            next_seq: Arc::new(AtomicU64::new(1)),
            dropped: Arc::new(AtomicU64::new(0)),
            shutdown: Arc::new(AtomicBool::new(false)),
            config: Arc::new(Mutex::new(config)),
            scaffolding_port: Arc::new(AtomicU16::new(0)),
        };

        let (scaffolding_port, server_handle) = {
            let handlers = handlers::build(&emitter);
            match ScaffoldServer::start(handlers, 13448) {
                Ok(started) => started,
                Err(_) => {
                    let handlers = handlers::build(&emitter);
                    ScaffoldServer::start(handlers, 0).expect("scaffolding server on port 0")
                }
            }
        };
        emitter.set_scaffolding_port(scaffolding_port);

        let runtime = Arc::new(runtime);
        let handle = runtime.handle().clone();
        let thread_emitter = emitter.clone();
        let runtime_thread = std::thread::Builder::new()
            .name("conic-nexus".into())
            .spawn(move || {
                handle.block_on(run_main(thread_emitter, command_rx));
            })?;

        Ok(Arc::new(ConicContext {
            _runtime: runtime,
            command_tx,
            emitter,
            events_rx: Mutex::new(events_rx),
            runtime_thread: Mutex::new(Some(runtime_thread)),
            server_handle,
        }))
    }

    pub fn set_config(&self, config: ContextConfig) {
        let active = self.emitter.session().lock().state() != SessionStateId::Waiting;
        if active {
            return;
        }
        if let Err(error) = crate::overlay::process::ensure(&config.data_dir) {
            logline!(
                "Overlay",
                "cannot relocate easytier to {}: {error}",
                config.data_dir.display()
            );
        }
        *self.emitter.config.lock() = config;
    }

    pub fn emitter(&self) -> Emitter {
        self.emitter.clone()
    }

    pub fn poll_event(&self) -> Option<Notice> {
        self.events_rx.lock().try_recv().ok()
    }

    pub fn session_snapshot(&self) -> Snapshot {
        let session = self.emitter.session.lock();
        Snapshot::from(&session)
    }

    pub fn request_shutdown(&self) {
        self.emitter.shutdown.store(true, Ordering::Release);
        let _ = self.command_tx.send(Command::Shutdown);
    }

    pub fn destroy(&self) {
        self.emitter.reset_to_waiting_quietly();
        self.server_handle.shutdown();
        self.request_shutdown();
        if let Some(thread) = self.runtime_thread.lock().take() {
            let _ = thread.join();
        }
    }

    pub fn submit_create_room(
        &self,
        player_name: Option<String>,
        room_code: Option<String>,
        public_nodes: Vec<String>,
    ) {
        let _ = self.command_tx.send(Command::CreateRoom {
            player_name,
            room_code,
            public_nodes,
        });
    }

    pub fn submit_join_room(
        &self,
        room_code: String,
        player_name: Option<String>,
        public_nodes: Vec<String>,
    ) {
        let _ = self.command_tx.send(Command::JoinRoom {
            room_code,
            player_name,
            public_nodes,
        });
    }

    pub fn submit_set_waiting(&self) {
        let _ = self.command_tx.send(Command::SetWaiting);
    }
}

async fn run_main(emitter: Emitter, mut commands: UnboundedReceiver<Command>) {
    loop {
        if emitter.is_shutdown() {
            break;
        }
        let Some(command) = commands.recv().await else {
            break;
        };
        if emitter.is_shutdown() {
            break;
        }
        if handle_command(&emitter, command) {
            break;
        }
    }
}

/// Returns `true` when the caller should stop consuming commands.
fn handle_command(emitter: &Emitter, command: Command) -> bool {
    match command {
        Command::Shutdown => true,
        Command::SetWaiting => {
            emitter.reset_to_waiting();
            false
        }
        Command::CreateRoom {
            player_name,
            room_code,
            public_nodes,
        } => {
            let Some(room) = room_code
                .as_deref()
                .map(Room::parse)
                .unwrap_or(Some(Room::mint()))
            else {
                emitter.emit(Notice::Fault {
                    code: ErrorCode::InvalidRoomCode as u32,
                    message: format!("invalid room code: {:?}", room_code),
                });
                return false;
            };

            let token = {
                let mut session = emitter.session.lock();
                if session.state() != SessionStateId::Waiting {
                    emitter.emit(Notice::Fault {
                        code: ErrorCode::Busy as u32,
                        message: "a session is already active".into(),
                    });
                    return false;
                }
                session.room = Some(room.clone());
                session.port = None;
                session.state = SessionStateId::HostScanning;
                session.commit()
            };

            {
                let session = emitter.session.lock();
                emitter.emit(Notice::StateChanged {
                    state: session.state,
                    version: session.version(),
                });
            }

            let running = emitter.clone();
            let config = emitter.config();
            std::thread::spawn(move || {
                flows::run_host(running, token, room, player_name, public_nodes, config);
            });
            false
        }
        Command::JoinRoom {
            room_code,
            player_name,
            public_nodes,
        } => {
            let Some(room) = Room::parse(&room_code) else {
                emitter.emit(Notice::Fault {
                    code: ErrorCode::InvalidRoomCode as u32,
                    message: format!("invalid room code: {room_code}"),
                });
                return false;
            };

            let token = {
                let mut session = emitter.session.lock();
                if session.state() != SessionStateId::Waiting {
                    emitter.emit(Notice::Fault {
                        code: ErrorCode::Busy as u32,
                        message: "a session is already active".into(),
                    });
                    return false;
                }
                session.room = Some(room.clone());
                session.port = None;
                session.state = SessionStateId::GuestConnecting;
                session.commit()
            };

            {
                let session = emitter.session.lock();
                emitter.emit(Notice::StateChanged {
                    state: session.state,
                    version: session.version(),
                });
            }

            let running = emitter.clone();
            let config = emitter.config();
            std::thread::spawn(move || {
                flows::run_guest(running, token, room, player_name, public_nodes, config);
            });
            false
        }
    }
}
