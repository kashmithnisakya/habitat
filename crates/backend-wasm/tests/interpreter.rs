//! Runs real agents on Wasmtime's interpreter, which is how they'd have to run on an iPhone.
//!
//! The other tests run agents the way this device would. Building with `--cfg habitat_interpreter`
//! runs all of them on the interpreter, and CI does that. These run on it in every build, so that
//! its limits are never left untested. They need the `wasm32-unknown-unknown` target, because they
//! build the sample agent in `examples/file-agent`.

mod support;

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use habitat_backend_wasm::{Execution, WasmBackend};
use habitat_core::backend::{
    Backend, DenyEverything, Event, LoadError, LoadedAgent, RunLimits, RunOutcome, StopSignal,
};
use habitat_core::home::AgentStorage;
use habitat_core::package::Package;
use tempfile::TempDir;

use support::file_agent_code;

const MANIFEST: &str = "[agent]\nname = \"file-agent\"\nversion = \"0.1.0\"\n\n[limits]\nmemory_mb = 64\nrun_seconds = 10\ndisk_mb = 1\n";
const MB: u64 = 1024 * 1024;
const DISK_LIMIT: u64 = 16 * MB;

fn interpreter() -> WasmBackend {
    WasmBackend::with_execution(Execution::Interpreter).unwrap()
}

fn limits(memory_mb: u64, run_time: Duration) -> RunLimits {
    RunLimits {
        memory_bytes: memory_mb * MB,
        run_time,
        disk_bytes: DISK_LIMIT,
    }
}

/// Plenty of room, for runs that aren't about limits.
fn roomy() -> RunLimits {
    limits(256, Duration::from_secs(60))
}

struct Fixture {
    _root: TempDir,
    storage: AgentStorage,
    agent: Box<dyn LoadedAgent>,
}

impl Fixture {
    fn new(backend: &WasmBackend, code: Vec<u8>) -> Self {
        let root = TempDir::new().unwrap();
        let storage = AgentStorage::open(root.path(), "file-agent").unwrap();
        let agent = backend
            .load(&Package::new(MANIFEST, code).unwrap())
            .unwrap();
        Self {
            _root: root,
            storage,
            agent,
        }
    }

    /// The sample agent, on the interpreter.
    fn file_agent() -> Self {
        Self::new(&interpreter(), file_agent_code().to_vec())
    }

    fn run(&self, message: &str, limits: &RunLimits) -> RunOutcome {
        self.agent.run(
            &Event::UserMessage(message.to_string()),
            self.storage.home(DISK_LIMIT).unwrap(),
            limits,
            &StopSignal::default(),
            Box::new(DenyEverything),
        )
    }

    /// Runs a command that has to succeed.
    fn ok(&self, message: &str) {
        assert_eq!(
            self.run(message, &roomy()),
            RunOutcome::Completed,
            "{message}"
        );
    }
}

/// Fails a test instead of hanging it, if a limit doesn't work.
fn within_a_minute<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || sender.send(work()));
    receiver
        .recv_timeout(Duration::from_secs(60))
        .expect("the agent wasn't stopped")
}

#[test]
fn new_runs_agents_the_way_that_suits_this_device() {
    let expected = if cfg!(any(target_os = "ios", habitat_interpreter)) {
        Execution::Interpreter
    } else {
        Execution::MachineCode
    };
    assert_eq!(Execution::for_this_device(), expected);
    assert_eq!(WasmBackend::new().unwrap().execution(), expected);
    assert_eq!(interpreter().execution(), Execution::Interpreter);
}

#[test]
fn an_agent_keeps_its_files_but_not_its_memory() {
    let fixture = Fixture::file_agent();
    fixture.ok("write notes/today.txt hello there");
    fixture.ok("expect notes/today.txt hello there");
    assert_eq!(
        fixture
            .storage
            .home(DISK_LIMIT)
            .unwrap()
            .read("notes/today.txt")
            .unwrap(),
        b"hello there"
    );
    fixture.ok("remember");
    fixture.ok("expect-forgotten");
    fixture.ok("expect-list . notes/");
}

#[test]
fn an_agent_still_cant_reach_outside_its_home() {
    let fixture = Fixture::file_agent();
    fixture.ok("expect-denied-outside");
    fixture.ok("expect-error ../grants.db invalid-request");
    fixture.ok("expect-error /etc/passwd invalid-request");
    let RunOutcome::Failed(_) = fixture.run("write ../grants.db changed", &roomy()) else {
        panic!("the write wasn't refused");
    };
}

#[test]
fn a_loop_is_stopped_on_time() {
    within_a_minute(|| {
        let fixture = Fixture::file_agent();
        let short = limits(256, Duration::from_millis(300));
        let start = Instant::now();
        assert_eq!(fixture.run("loop-forever", &short), RunOutcome::TimeLimit);
        let elapsed = start.elapsed();
        assert!(elapsed >= short.run_time, "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");

        // The same agent runs again as normal.
        fixture.ok("check-clock-and-random");
    });
}

#[test]
fn the_memory_limit_holds() {
    within_a_minute(|| {
        let fixture = Fixture::file_agent();
        let tiny = limits(32, Duration::from_secs(60));
        assert_eq!(
            fixture.run("allocate-forever", &tiny),
            RunOutcome::MemoryLimit
        );
        assert_eq!(fixture.run("allocate 64", &tiny), RunOutcome::MemoryLimit);
        assert_eq!(fixture.run("allocate 16", &tiny), RunOutcome::Completed);
    });
}

#[test]
fn a_crash_is_reported_and_the_next_run_still_works() {
    let fixture = Fixture::file_agent();
    fixture.ok("write state.txt saved");
    let RunOutcome::Crashed(reason) = fixture.run("panic", &roomy()) else {
        panic!("the crash wasn't reported");
    };
    assert!(reason.contains("unreachable"), "{reason}");
    fixture.ok("expect state.txt saved");
}

#[test]
fn traps_are_reported_without_crashing_the_host() {
    for (body, expected) in [
        ("unreachable", "unreachable"),
        ("i32.const 0 i32.const 0 i32.div_s", "divide by zero"),
        ("i32.const 1000000 i32.load", "out of bounds"),
    ] {
        let code = wat::parse_str(format!(
            r#"(component
                (core module $main
                    (memory (export "memory") 1)
                    (func (export "handle-event") (param i32 i32 i32) (result i32) {body})
                    (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
                        i32.const 1024))
                (core instance $i (instantiate $main))
                (alias core export $i "memory" (core memory $memory))
                (type $event (variant (case "user-message" string) (case "scheduled" string)))
                (export $exported "event" (type $event))
                (func (export "handle-event")
                    (param "event" $exported) (result (result (error string)))
                    (canon lift (core func $i "handle-event")
                        (memory $memory)
                        (realloc (core func $i "cabi_realloc"))
                        string-encoding=utf8)))"#
        ))
        .unwrap();
        let fixture = Fixture::new(&interpreter(), code);
        let RunOutcome::Crashed(reason) = fixture.run("anything", &roomy()) else {
            panic!("{body} wasn't reported");
        };
        assert!(reason.contains(expected), "{body}: {reason}");
    }
}

#[test]
fn imports_outside_the_api_still_fail_to_load() {
    for (import, name) in [
        (
            r#"(import "wasi:sockets/tcp@0.2.0" (instance))"#,
            "wasi:sockets/tcp@0.2.0",
        ),
        (r#"(import "open-socket" (func))"#, "open-socket"),
        (
            r#"(import "habitat:host/secrets@0.1.0" (instance))"#,
            "habitat:host/secrets@0.1.0",
        ),
    ] {
        let code = wat::parse_str(format!("(component {import})")).unwrap();
        let package = Package::new(MANIFEST, code).unwrap();
        match interpreter().load(&package) {
            Ok(_) => panic!("{import} loaded"),
            Err(error) => assert_eq!(error, LoadError::ForbiddenImport(name.to_string())),
        }
    }
}
