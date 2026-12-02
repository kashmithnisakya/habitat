//! Throwaway library that checks and measures how Wasmtime behaves inside an iPhone app.
//!
//! It follows `android/feasibility`, with the same guests and the same modes, so that the two
//! sets of results can be compared.

use std::ffi::{CStr, CString, c_char};
use std::panic::UnwindSafe;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use std::{fs, mem, thread};

use wasmtime::component::{Component, ComponentNamedList, Lift, Linker, Lower};
use wasmtime::{Config, Engine, Result, Store, StoreContextMut, bail};
#[cfg(feature = "compiler")]
use wasmtime::{Trap, UpdateDeadline};

macro_rules! guest_file {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/", $name))
    };
}

const BUILD_ID: &str = env!("GUEST_BUILD_ID");

const INPUT: i32 = 20;
const EXPECTED: i32 = 41;

/// Rounds of the CPU workload, and the hash they must produce in every mode.
const CPU_ROUNDS: i32 = 10_000;
const CPU_EXPECTED: i32 = 98945954;
const WAIT_COUNT: i32 = 10;
const WAIT_MS: i32 = 100;
const WARM_RUNS: usize = 101;

/// The time limit for the guest that won't stop, and how often the clock is checked. Habitat's
/// real backend also checks every 50 ms.
#[cfg(feature = "compiler")]
const TIME_LIMIT: Duration = Duration::from_millis(200);
#[cfg(feature = "compiler")]
const TICK: Duration = Duration::from_millis(50);
/// Enough work to outlast the limit many times over, but not for ever. If the limit didn't work,
/// the check would report that after a minute or two instead of hanging.
#[cfg(feature = "compiler")]
const RUNAWAY_ROUNDS: i32 = 1_000_000;

/// The ways to compile and load a guest component.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// Cranelift compiles to machine code on the device.
    CraneliftOnDevice,
    /// Machine code compiled at build time.
    CraneliftPrecompiled,
    /// Cranelift compiles to Pulley bytecode on the device.
    PulleyOnDevice,
    /// Pulley bytecode compiled at build time.
    PulleyPrecompiled,
    /// Cranelift compiles to machine code on the device, saves it, and loads the saved file.
    CraneliftCompileFirst,
    /// Loads the machine code that an earlier process saved, without compiling.
    CraneliftCompileAgain,
    /// Cranelift compiles to Pulley bytecode on the device, saves it, and loads the saved file.
    PulleyCompileFirst,
    /// Loads the Pulley bytecode that an earlier process saved, without compiling.
    PulleyCompileAgain,
}

/// The order matters: each `CompileAgain` mode loads what its `CompileFirst` mode saved.
#[cfg(feature = "compiler")]
pub const MODES: &[Mode] = &[
    Mode::CraneliftOnDevice,
    Mode::CraneliftPrecompiled,
    Mode::PulleyOnDevice,
    Mode::PulleyPrecompiled,
    Mode::CraneliftCompileFirst,
    Mode::CraneliftCompileAgain,
    Mode::PulleyCompileFirst,
    Mode::PulleyCompileAgain,
];

/// Without a compiler, the only thing this library can load is Pulley bytecode from elsewhere.
#[cfg(not(feature = "compiler"))]
pub const MODES: &[Mode] = &[Mode::PulleyPrecompiled];

fn uses_pulley(mode: Mode) -> bool {
    matches!(
        mode,
        Mode::PulleyOnDevice
            | Mode::PulleyPrecompiled
            | Mode::PulleyCompileFirst
            | Mode::PulleyCompileAgain
    )
}

/// The test agents. Both have the same exports, but `Large` also contains unused code.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Guest {
    Hello,
    Large,
}

pub const GUESTS: [Guest; 2] = [Guest::Hello, Guest::Large];

fn guest_bytes(guest: Guest, mode: Mode) -> &'static [u8] {
    match (guest, mode) {
        (Guest::Hello, Mode::PulleyPrecompiled) => guest_file!("hello.pulley.cwasm"),
        (Guest::Large, Mode::PulleyPrecompiled) => guest_file!("large.pulley.cwasm"),
        #[cfg(feature = "compiler")]
        (Guest::Hello, Mode::CraneliftPrecompiled) => guest_file!("hello.native.cwasm"),
        #[cfg(feature = "compiler")]
        (Guest::Large, Mode::CraneliftPrecompiled) => guest_file!("large.native.cwasm"),
        #[cfg(feature = "compiler")]
        (Guest::Hello, _) => guest_file!("hello.wasm"),
        #[cfg(feature = "compiler")]
        (Guest::Large, _) => guest_file!("large.wasm"),
        // Left out of a build with no compiler, so that its size is only what it needs.
        #[cfg(not(feature = "compiler"))]
        _ => &[],
    }
}

fn guest_path(dir: &Path, guest: Guest, mode: Mode) -> PathBuf {
    let kind = match mode {
        Mode::CraneliftPrecompiled => "native",
        Mode::PulleyPrecompiled => "pulley",
        _ => "wasm",
    };
    dir.join(format!("{guest:?}-{kind}-{BUILD_ID}"))
}

/// Where the compile-once modes keep the code they compile on the device.
fn saved_path(dir: &Path, guest: Guest, mode: Mode) -> PathBuf {
    let kind = if uses_pulley(mode) {
        "pulley"
    } else {
        "native"
    };
    dir.join(format!("{guest:?}-saved-{kind}-{BUILD_ID}"))
}

/// Compiles a guest and saves the result. The rename means that a crash can't leave a partly
/// written file at the path that later starts load.
#[cfg(feature = "compiler")]
fn compile_and_save(engine: &Engine, source: &Path, saved: &Path) -> Result<()> {
    let compiled = engine.precompile_component(&fs::read(source)?)?;
    let partial = saved.with_extension("partial");
    fs::write(&partial, compiled)?;
    fs::rename(&partial, saved)?;
    Ok(())
}

/// Writes any missing guest files to the app's private storage. Guests load from files, as real
/// agents would, so memory use doesn't include the copies embedded in this library.
pub fn prepare_guests(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    for guest in GUESTS {
        for &mode in MODES {
            let path = guest_path(dir, guest, mode);
            if !path.exists() {
                let partial = path.with_extension("partial");
                fs::write(&partial, guest_bytes(guest, mode))?;
                fs::rename(&partial, &path)?;
            }
        }
    }
    Ok(())
}

fn load(dir: &Path, guest: Guest, mode: Mode) -> Result<(Engine, Component)> {
    let mut config = Config::new();
    if uses_pulley(mode) {
        config.target("pulley64")?;
    }
    let engine = Engine::new(&config)?;
    let path = guest_path(dir, guest, mode);
    let saved = saved_path(dir, guest, mode);
    let component = match mode {
        #[cfg(feature = "compiler")]
        Mode::CraneliftOnDevice | Mode::PulleyOnDevice => Component::from_file(&engine, &path)?,
        // SAFETY: prepare_guests wrote this file to private storage, from bytes that build.rs
        // produced with this exact Wasmtime version. Precompiled code must never be loaded from
        // an untrusted source.
        Mode::CraneliftPrecompiled | Mode::PulleyPrecompiled => unsafe {
            Component::deserialize_file(&engine, &path)?
        },
        // SAFETY: this app compiled the file from validated WebAssembly, and saved it to private
        // storage under a name that's unique to this build.
        #[cfg(feature = "compiler")]
        Mode::CraneliftCompileFirst | Mode::PulleyCompileFirst => unsafe {
            compile_and_save(&engine, &path, &saved)?;
            Component::deserialize_file(&engine, &saved)?
        },
        // SAFETY: as above. A file from an earlier process is only trusted because nothing else
        // can write to private storage.
        Mode::CraneliftCompileAgain | Mode::PulleyCompileAgain => unsafe {
            Component::deserialize_file(&engine, &saved)?
        },
        #[cfg(not(feature = "compiler"))]
        _ => bail!("{mode:?} needs a compiler, and this build has none"),
    };
    Ok((engine, component))
}

/// The host functions. The store's data counts the calls to `double`.
fn host_linker(engine: &Engine) -> Result<Linker<u32>> {
    let mut linker = Linker::<u32>::new(engine);
    linker.root().func_wrap(
        "double",
        |mut context: StoreContextMut<'_, u32>, (x,): (i32,)| {
            *context.data_mut() += 1;
            Ok((x * 2,))
        },
    )?;
    linker
        .root()
        .func_wrap("wait", |_: StoreContextMut<'_, u32>, (ms,): (i32,)| {
            thread::sleep(Duration::from_millis(ms as u64));
            Ok(())
        })?;
    Ok(linker)
}

/// Creates a new instance and calls one export. Returns the result and the `double` call count.
fn call<Params, Results>(
    linker: &Linker<u32>,
    component: &Component,
    name: &str,
    params: Params,
) -> Result<(Results, u32)>
where
    Params: ComponentNamedList + Lower,
    Results: ComponentNamedList + Lift,
{
    let mut store = Store::new(linker.engine(), 0);
    let instance = linker.instantiate(&mut store, component)?;
    let func = instance.get_typed_func::<Params, Results>(&mut store, name)?;
    let results = func.call(&mut store, params)?;
    Ok((results, *store.data()))
}

fn call_run(linker: &Linker<u32>, component: &Component) -> Result<Duration> {
    let start = Instant::now();
    let ((result,), host_calls) = call::<(i32,), (i32,)>(linker, component, "run", (INPUT,))?;
    let elapsed = start.elapsed();
    if result != EXPECTED || host_calls != 1 {
        bail!("run({INPUT}) returned {result} with {host_calls} host calls");
    }
    Ok(elapsed)
}

/// Confirms that an out-of-bounds read traps and comes back as an error.
fn expect_trap(linker: &Linker<u32>, component: &Component) -> Result<()> {
    match call::<(), (i32,)>(linker, component, "read-out-of-bounds", ()) {
        Ok(((value,), _)) => bail!("out-of-bounds read returned {value} instead of trapping"),
        Err(_) => Ok(()),
    }
}

/// Runs every check for one mode and returns a description of the result.
pub fn check_mode(dir: &Path, mode: Mode) -> Result<String> {
    prepare_guests(dir)?;
    let start = Instant::now();
    let (engine, component) = load(dir, Guest::Hello, mode)?;
    let loaded = start.elapsed();

    let linker = host_linker(&engine)?;
    let ran = call_run(&linker, &component)?;

    expect_trap(&linker, &component)?;

    // The engine must keep working after a trap.
    call_run(&linker, &component)?;

    Ok(format!(
        "run({INPUT})={EXPECTED}, host called, trap caught, load {} us, run {} us",
        loaded.as_micros(),
        ran.as_micros()
    ))
}

/// Confirms that the interpreter rejects machine code, and a saved file that's cut short. This
/// only loads with the interpreter, so it can run where machine code can't.
#[cfg(feature = "compiler")]
pub fn check_bad_saved_files(dir: &Path) -> Result<String> {
    const GUEST: Guest = Guest::Hello;
    prepare_guests(dir)?;
    load(dir, GUEST, Mode::PulleyCompileFirst)?;
    let saved = saved_path(dir, GUEST, Mode::PulleyCompileAgain);

    fs::write(&saved, guest_bytes(GUEST, Mode::CraneliftPrecompiled))?;
    if load(dir, GUEST, Mode::PulleyCompileAgain).is_ok() {
        bail!("the interpreter loaded machine code");
    }

    load(dir, GUEST, Mode::PulleyCompileFirst)?;
    let bytes = fs::read(&saved)?;
    fs::write(&saved, &bytes[..bytes.len() / 2])?;
    if load(dir, GUEST, Mode::PulleyCompileAgain).is_ok() {
        bail!("loaded a file that was cut short");
    }

    fs::remove_file(&saved)?;
    Ok("machine code and cut-short file rejected by the interpreter".to_string())
}

/// Confirms that a guest that won't stop can be stopped from outside under the interpreter.
/// Habitat's real backend enforces its time limit this way, with Wasmtime's epoch interruption,
/// and that has to be compiled into the guest's code. So it's worth checking for Pulley bytecode.
#[cfg(feature = "compiler")]
pub fn check_pulley_time_limit(dir: &Path) -> Result<String> {
    use std::sync::mpsc::{self, RecvTimeoutError};

    prepare_guests(dir)?;
    let mut config = Config::new();
    config.target("pulley64")?;
    config.epoch_interruption(true);
    let engine = Engine::new(&config)?;
    let path = guest_path(dir, Guest::Hello, Mode::PulleyOnDevice);
    let component = Component::from_file(&engine, &path)?;
    let linker = host_linker(&engine)?;

    let mut store = Store::new(&engine, 0);
    let deadline = Instant::now() + TIME_LIMIT;
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(move |_| {
        if Instant::now() >= deadline {
            Err(Trap::Interrupt.into())
        } else {
            Ok(UpdateDeadline::Continue(1))
        }
    });
    let instance = linker.instantiate(&mut store, &component)?;
    let cpu = instance.get_typed_func::<(i32,), (i32,)>(&mut store, "cpu")?;

    // Ticks until the run is over, which dropping `done` tells it.
    let (done, finished) = mpsc::channel::<()>();
    let ticker = {
        let engine = engine.clone();
        thread::spawn(move || {
            while finished.recv_timeout(TICK) == Err(RecvTimeoutError::Timeout) {
                engine.increment_epoch();
            }
        })
    };
    let start = Instant::now();
    let result = cpu.call(&mut store, (RUNAWAY_ROUNDS,));
    let elapsed = start.elapsed();
    drop(done);
    if ticker.join().is_err() {
        bail!("the timer thread panicked");
    }

    match result {
        Ok(_) => bail!(
            "the guest ran to the end in {} ms, past a limit of {} ms",
            elapsed.as_millis(),
            TIME_LIMIT.as_millis()
        ),
        Err(error) if error.downcast_ref::<Trap>() == Some(&Trap::Interrupt) => Ok(format!(
            "a guest that won't stop was stopped after {} ms, with a limit of {} ms",
            elapsed.as_millis(),
            TIME_LIMIT.as_millis()
        )),
        Err(error) => bail!("the guest stopped for another reason: {error:#}"),
    }
}

fn report_line(name: &str, check: impl FnOnce() -> Result<String> + UnwindSafe) -> String {
    match std::panic::catch_unwind(check) {
        Ok(Ok(details)) => format!("PASS {name}: {details}"),
        Ok(Err(error)) => format!("FAIL {name}: {error:#}"),
        Err(_) => format!("FAIL {name}: panicked"),
    }
}

/// The names of the checks that aren't modes. A build with no compiler doesn't have them.
pub const BAD_SAVED_FILES: &str = "BadSavedFiles";
pub const PULLEY_TIME_LIMIT: &str = "PulleyTimeLimit";

fn mode_report(dir: &Path, mode: Mode) -> String {
    report_line(&format!("{mode:?}"), || check_mode(dir, mode))
}

/// Runs one check by its name, with one line that starts with PASS or FAIL. Returns nothing if
/// this build has no check with that name.
pub fn check_report(dir: &Path, name: &str) -> Option<String> {
    #[cfg(feature = "compiler")]
    match name {
        BAD_SAVED_FILES => return Some(report_line(name, || check_bad_saved_files(dir))),
        PULLEY_TIME_LIMIT => return Some(report_line(name, || check_pulley_time_limit(dir))),
        _ => {}
    }
    parse_mode(name).map(|mode| mode_report(dir, mode))
}

/// Runs every check, with one line each. Lines start with PASS or FAIL.
pub fn run_checks(dir: &Path) -> String {
    #[cfg_attr(not(feature = "compiler"), expect(unused_mut))]
    let mut lines: Vec<String> = MODES.iter().map(|&mode| mode_report(dir, mode)).collect();
    #[cfg(feature = "compiler")]
    lines.extend([
        report_line(BAD_SAVED_FILES, || check_bad_saved_files(dir)),
        report_line(PULLEY_TIME_LIMIT, || check_pulley_time_limit(dir)),
    ]);
    lines.join("\n")
}

/// The highest resident memory of this process so far, in KB.
fn peak_memory_kb() -> Result<u64> {
    // SAFETY: getrusage only writes to the zeroed struct it's given.
    let usage = unsafe {
        let mut usage: libc::rusage = mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) != 0 {
            bail!("getrusage failed");
        }
        usage
    };
    let peak = usage.ru_maxrss as u64;
    // Apple's systems report bytes, and the others report KB.
    Ok(if cfg!(target_vendor = "apple") {
        peak / 1024
    } else {
        peak
    })
}

/// The CPU time this thread has used so far.
fn thread_cpu_time() -> Result<Duration> {
    // SAFETY: clock_gettime only writes to the zeroed struct it's given.
    let time = unsafe {
        let mut time: libc::timespec = mem::zeroed();
        if libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) != 0 {
            bail!("clock_gettime failed");
        }
        time
    };
    Ok(Duration::new(time.tv_sec as u64, time.tv_nsec as u32))
}

/// Returns the elapsed time and thread CPU time of `work`, and its result.
fn timed<T>(work: impl FnOnce() -> Result<T>) -> Result<(Duration, Duration, T)> {
    let cpu_start = thread_cpu_time()?;
    let start = Instant::now();
    let result = work()?;
    let elapsed = start.elapsed();
    Ok((elapsed, thread_cpu_time()? - cpu_start, result))
}

/// Measures one guest in one mode. Each measurement needs a new process, because the peak memory
/// figure can't be reset. Returns one comma-separated row: see the header in `measure.sh`.
pub fn measure(dir: &Path, mode: Mode, guest: Guest, app_ms: i64) -> Result<String> {
    prepare_guests(dir)?;
    let base_kb = peak_memory_kb()?;

    let start = Instant::now();
    let (engine, component) = load(dir, guest, mode)?;
    let linker = host_linker(&engine)?;
    call_run(&linker, &component)?;
    let cold = start.elapsed();

    let mut warm = (0..WARM_RUNS)
        .map(|_| call_run(&linker, &component))
        .collect::<Result<Vec<_>>>()?;
    warm.sort();
    let warm = warm[WARM_RUNS / 2];

    let (cpu_elapsed, cpu_time, ((hash,), _)) =
        timed(|| call::<(i32,), (i32,)>(&linker, &component, "cpu", (CPU_ROUNDS,)))?;
    if hash != CPU_EXPECTED {
        bail!("cpu({CPU_ROUNDS}) returned {hash}, expected {CPU_EXPECTED}");
    }

    let (wait_elapsed, wait_time, _) = timed(|| {
        call::<(i32, i32), (i32,)>(&linker, &component, "wait-loop", (WAIT_COUNT, WAIT_MS))
    })?;

    let peak_kb = peak_memory_kb()?;
    let loaded_file = match mode {
        Mode::CraneliftCompileFirst
        | Mode::CraneliftCompileAgain
        | Mode::PulleyCompileFirst
        | Mode::PulleyCompileAgain => saved_path(dir, guest, mode),
        _ => guest_path(dir, guest, mode),
    };
    let file_kb = fs::metadata(loaded_file)?.len().div_ceil(1024);
    Ok(format!(
        "{mode:?},{guest:?},{file_kb},{app_ms},{},{},{base_kb},{peak_kb},{},{},{},{}",
        cold.as_micros(),
        warm.as_micros(),
        cpu_elapsed.as_micros(),
        cpu_time.as_micros(),
        wait_elapsed.as_micros(),
        wait_time.as_micros(),
    ))
}

/// Finds a mode that this build has, by its name.
pub fn parse_mode(name: &str) -> Option<Mode> {
    MODES
        .iter()
        .copied()
        .find(|mode| format!("{mode:?}") == name)
}

fn parse_guest(name: &str) -> Option<Guest> {
    GUESTS
        .into_iter()
        .find(|guest| format!("{guest:?}") == name)
}

/// Runs one measurement. The line starts with MEASURE or FAIL.
pub fn measure_report(dir: &Path, mode: &str, guest: &str, app_ms: i64) -> String {
    let (Some(mode), Some(guest)) = (parse_mode(mode), parse_guest(guest)) else {
        return format!("FAIL unknown mode or guest: {mode} {guest}");
    };
    match std::panic::catch_unwind(|| measure(dir, mode, guest, app_ms)) {
        Ok(Ok(row)) => format!("MEASURE,{row}"),
        Ok(Err(error)) => format!("FAIL {mode:?} {guest:?}: {error:#}"),
        Err(_) => format!("FAIL {mode:?} {guest:?}: panicked"),
    }
}

/// Copies text that Swift passed in. Text that isn't valid UTF-8 has the bad parts replaced.
///
/// # Safety
///
/// `text` must be null, or point to a NUL-terminated string that stays valid during this call.
unsafe fn text_from_swift(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the caller promises a valid NUL-terminated string, and it's copied before returning.
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

/// What Swift gets if it passes no folder. Without this, files would go in the current folder.
const NO_FOLDER: &str = "FAIL no folder was given";

/// Hands text to Swift, which gives it back to `habitat_feasibility_free`.
fn text_for_swift(text: String) -> *mut c_char {
    // The reports are made here and never hold a NUL. If one ever did, Swift gets an empty string.
    CString::new(text).unwrap_or_default().into_raw()
}

/// Runs every check, storing its files in `dir`. Returns the report, which the caller must pass
/// to `habitat_feasibility_free`.
///
/// # Safety
///
/// `dir` must be null, or point to a NUL-terminated string that stays valid during this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn habitat_feasibility_run_checks(dir: *const c_char) -> *mut c_char {
    // SAFETY: the caller's promise about `dir` is the one that text_from_swift needs.
    let dir = unsafe { text_from_swift(dir) };
    if dir.is_empty() {
        return text_for_swift(NO_FOLDER.to_string());
    }
    text_for_swift(run_checks(Path::new(&dir)))
}

/// Runs one measurement, storing its files in `dir`. Returns one line, which the caller must pass
/// to `habitat_feasibility_free`.
///
/// # Safety
///
/// `dir`, `mode` and `guest` must each be null, or point to a NUL-terminated string that stays
/// valid during this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn habitat_feasibility_measure(
    dir: *const c_char,
    mode: *const c_char,
    guest: *const c_char,
    app_ms: i64,
) -> *mut c_char {
    // SAFETY: the caller's promise about each pointer is the one that text_from_swift needs.
    let (dir, mode, guest) = unsafe {
        (
            text_from_swift(dir),
            text_from_swift(mode),
            text_from_swift(guest),
        )
    };
    if dir.is_empty() {
        return text_for_swift(NO_FOLDER.to_string());
    }
    text_for_swift(measure_report(Path::new(&dir), &mode, &guest, app_ms))
}

/// Frees text that one of the functions above returned.
///
/// # Safety
///
/// `text` must be null, or a pointer that one of the functions above returned and that hasn't
/// been freed yet.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn habitat_feasibility_free(text: *mut c_char) {
    if !text.is_null() {
        // SAFETY: the caller promises that this came from CString::into_raw in text_for_swift,
        // and that it's only freed once.
        drop(unsafe { CString::from_raw(text) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("habitat-feasibility-ios-{name}-{BUILD_ID}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn every_mode_passes() {
        let dir = test_dir("modes");
        for &mode in MODES {
            check_mode(&dir, mode).unwrap_or_else(|error| panic!("{mode:?}: {error:#}"));
        }
    }

    #[test]
    fn report_has_only_passing_lines() {
        let report = run_checks(&test_dir("report"));
        assert!(report.lines().count() >= MODES.len(), "{report}");
        assert!(
            report.lines().all(|line| line.starts_with("PASS ")),
            "{report}"
        );
    }

    #[test]
    fn every_guest_and_mode_can_be_measured() {
        let dir = test_dir("measure");
        for guest in GUESTS {
            for &mode in MODES {
                let row = measure_report(&dir, &format!("{mode:?}"), &format!("{guest:?}"), 1);
                assert!(row.starts_with("MEASURE,"), "{row}");
                assert_eq!(row.split(',').count(), 13, "{row}");
            }
        }
    }

    #[test]
    fn unknown_names_are_rejected() {
        let report = measure_report(&test_dir("names"), "Nope", "Hello", 1);
        assert!(report.starts_with("FAIL "), "{report}");
    }

    #[test]
    fn the_report_survives_the_trip_to_swift_and_back() {
        let dir = CString::new(test_dir("swift").to_str().unwrap()).unwrap();
        // SAFETY: `dir` is a valid string, and the report is freed once, by the function for it.
        let report = unsafe {
            let raw = habitat_feasibility_run_checks(dir.as_ptr());
            let report = CStr::from_ptr(raw).to_str().unwrap().to_owned();
            habitat_feasibility_free(raw);
            report
        };
        assert!(report.lines().all(|line| line.starts_with("PASS ")));
    }

    #[test]
    fn a_missing_folder_is_refused_and_nothing_is_written() {
        /// Takes the text from one of the functions for Swift, and frees it.
        ///
        /// # Safety
        ///
        /// `raw` must have just come from one of those functions.
        unsafe fn take(raw: *mut c_char) -> String {
            // SAFETY: the caller promises that Rust made this string, and it's freed once.
            unsafe {
                let text = CStr::from_ptr(raw).to_str().unwrap().to_owned();
                habitat_feasibility_free(raw);
                text
            }
        }
        let files_here = || fs::read_dir(".").unwrap().count();
        let before = files_here();
        let empty = CString::default();
        let name = CString::new("Hello").unwrap();
        // SAFETY: every pointer is null or a valid string, and each result is freed once.
        unsafe {
            assert_eq!(
                take(habitat_feasibility_run_checks(std::ptr::null())),
                NO_FOLDER
            );
            assert_eq!(
                take(habitat_feasibility_run_checks(empty.as_ptr())),
                NO_FOLDER
            );
            let measured =
                habitat_feasibility_measure(std::ptr::null(), name.as_ptr(), name.as_ptr(), 1);
            assert_eq!(take(measured), NO_FOLDER);
            habitat_feasibility_free(std::ptr::null_mut());
        }
        assert_eq!(files_here(), before);
    }

    #[cfg(feature = "compiler")]
    mod with_a_compiler {
        use super::*;

        #[test]
        fn compile_again_only_loads_the_saved_file() {
            let dir = test_dir("again");
            prepare_guests(&dir).unwrap();
            assert!(load(&dir, Guest::Hello, Mode::PulleyCompileAgain).is_err());
            load(&dir, Guest::Hello, Mode::PulleyCompileFirst).unwrap();
            load(&dir, Guest::Hello, Mode::PulleyCompileAgain).unwrap();
            let saved = saved_path(&dir, Guest::Hello, Mode::PulleyCompileAgain);
            assert!(!saved.with_extension("partial").exists());
        }

        #[test]
        fn bad_saved_files_are_rejected() {
            check_bad_saved_files(&test_dir("bad")).unwrap();
        }

        #[test]
        fn a_guest_that_wont_stop_is_stopped_under_the_interpreter() {
            let start = Instant::now();
            check_pulley_time_limit(&test_dir("limit")).unwrap();
            // Far less than the guest would take to finish, with room for a slow computer.
            assert!(start.elapsed() < Duration::from_secs(20));
        }

        #[test]
        fn the_checks_that_arent_modes_can_be_run_by_name() {
            let dir = test_dir("names-of-checks");
            for name in [BAD_SAVED_FILES, PULLEY_TIME_LIMIT] {
                let line = check_report(&dir, name).unwrap();
                assert!(line.starts_with(&format!("PASS {name}: ")), "{line}");
            }
            assert!(check_report(&dir, "Nope").is_none());
        }

        #[test]
        fn precompiled_code_for_the_wrong_engine_is_rejected() {
            let engine = Engine::default();
            // SAFETY: these bytes came from build.rs, and the engine is expected to refuse them.
            let result = unsafe {
                Component::deserialize(&engine, guest_bytes(Guest::Hello, Mode::PulleyPrecompiled))
            };
            assert!(result.is_err());
        }

        #[test]
        fn large_guest_is_a_few_mb() {
            let size = guest_bytes(Guest::Large, Mode::CraneliftOnDevice).len();
            assert!((1_500_000..3_000_000).contains(&size), "{size} bytes");
        }
    }

    #[cfg(not(feature = "compiler"))]
    #[test]
    fn a_build_with_no_compiler_only_has_the_interpreter() {
        assert_eq!(MODES, [Mode::PulleyPrecompiled]);
        assert!(parse_mode("PulleyOnDevice").is_none());
        let error = load(&test_dir("none"), Guest::Hello, Mode::PulleyOnDevice).unwrap_err();
        assert!(error.to_string().contains("needs a compiler"), "{error:#}");
    }
}
