# iPhone feasibility test

This throwaway app checks whether Wasmtime can be embedded in an iPhone app, whether its Pulley interpreter can run a WebAssembly component there, and what that costs ([#40](https://github.com/kashmithnisakya/habitat/issues/40)). The [draft report](../../docs/feasibility-iphone.md) says what the results mean for the plan.

It uses the same [test component](rust/guest.wat) and the same eight modes as the [Android test](../../android/feasibility/README.md), so that the two can be compared. In each mode, it confirms that the host function is called, that an out-of-bounds memory read traps without crashing the app, and that the engine still works afterwards.

It isn't the real Habitat app.

## Results

| Check | Result |
|---|---|
| Library tests on macOS (arm64) | Pass, with and without a compiler |
| Cross-compile for `aarch64-apple-ios` and `aarch64-apple-ios-sim` | Pass, with no patches |
| A Swift app calls the library and reads its report | Pass |
| App binary for an iPhone | 23.8 MB, or about 12.4 MB without the embedded test agents |
| The same, with no compiler in it | 8.7 MB, or about 4.7 MB without the embedded test agents |
| Runs in an iPhone 17 simulator (iOS 27.2, 16 KB pages) | Pass in all modes below |
| Runs on a Mac that refuses unsigned executable memory | Pass in every Pulley mode. Machine code was refused |
| Loads and runs on a real iPhone | **Not tested yet** |
| Runs next to Flutter | **Not tested yet** |

### Modes

An iPhone only runs machine code that Apple has signed, so an app can't run code that it compiled. The simulator doesn't apply that rule. So the checks ran twice: in the simulator, and on a Mac with the rule switched on by [`check-no-machine-code.sh`](check-no-machine-code.sh).

| Mode | Where the code is compiled | In the simulator | With machine code refused |
|---|---|---|---|
| `CraneliftOnDevice` | On the device, to machine code | Pass | macOS killed the program |
| `CraneliftPrecompiled` | At build time, to machine code | Pass | Refused with an error |
| `PulleyOnDevice` | On the device, to Pulley bytecode | Pass | Pass |
| `PulleyPrecompiled` | At build time, to Pulley bytecode | Pass | Pass |
| `CraneliftCompileFirst` | On the device, to machine code, then saved and loaded from the file | Pass | Refused with an error |
| `CraneliftCompileAgain` | Not compiled. Loads the file saved by an earlier process | Pass | Refused with an error |
| `PulleyCompileFirst` | On the device, to Pulley bytecode, then saved and loaded from the file | Pass | Pass |
| `PulleyCompileAgain` | Not compiled. Loads the file saved by an earlier process | Pass | Pass |

- **The interpreter needs no executable memory.** Every Pulley mode passed with the rule on, including the ones where Cranelift compiles to Pulley bytecode on the device.
- **Machine code must never be tried on an iPhone.** Three modes got the error "unable to make memory executable". The fourth got no error: macOS killed the whole program.
- **The interpreter rejects machine code.** The `BadSavedFiles` check swaps a saved Pulley file for machine code, and then for a file that's cut short. Both fail to load. It passed in both places.
- **A time limit works under the interpreter.** The `PulleyTimeLimit` check runs a guest that won't stop, with a limit of 200 ms enforced the way Habitat's real backend does it, through Wasmtime's epoch interruption. The guest was stopped after 240 ms in the simulator, and after 219 ms with machine code refused.
- **Swift keeps working.** After Wasmtime had caught a trap, Swift's own errors and memory management still worked in the app.

### Limits of these results

- **The simulator isn't an iPhone:** its apps are Mac programs on the Mac's kernel. It has none of an iPhone's rules about executable memory, memory use or background work.
- **The Mac check covers one rule:** the hardened runtime refuses unsigned executable memory, as an iPhone does. It doesn't show how an iPhone behaves in any other way.
- **Nothing has run on a real iPhone:** the build for one links, and has never been signed, installed or started.
- **Flutter isn't here:** this app is plain Swift, so it says nothing about Wasmtime sharing a process with Flutter.
- **The guest is minimal:** it's a hand-written component, not a real agent, and it uses no WASI or strings.
- **It isn't the real bindings:** Swift calls three C functions. The real app will use UniFFI ([#31](https://github.com/kashmithnisakya/habitat/issues/31)).

Precompiled code must only be loaded from a trusted source, because Wasmtime doesn't validate it. The real project will need signing or similar protection if it ships precompiled agents.

## Measurements

[#40](https://github.com/kashmithnisakya/habitat/issues/40) stays open: these numbers come from a simulator on a Mac, not from an iPhone, and battery use hasn't been measured.

| Item | Value |
|---|---|
| Device | iPhone 17 simulator, iOS 27.2, 16 KB pages |
| Host | Mac mini with an Apple M4, 10 cores and 16 GB memory, macOS 27.2.1 |
| Runs | 15 for each mode and agent. Every value is a median |
| Raw data | [results/simulator-iphone17-ios27.csv](results/simulator-iphone17-ios27.csv) |

### Startup and memory

| Mode | Agent | File | Agent cold start (range) | Warm start | Memory added |
|---|---|---:|---:|---:|---:|
| `CraneliftOnDevice` | Hello | 1 KB | 5.2 ms (3.0–20.8) | 17 µs | 1.8 MB |
| `CraneliftPrecompiled` | Hello | 51 KB | 2.4 ms (0.6–3.5) | 21 µs | Too small to measure |
| `PulleyOnDevice` | Hello | 1 KB | 4.3 ms (1.3–9.3) | 20 µs | 1.9 MB |
| `PulleyPrecompiled` | Hello | 67 KB | 1.7 ms (0.5–2.4) | 24 µs | Too small to measure |
| `CraneliftOnDevice` | Large | 2,693 KB | 693 ms (659–804) | 5 µs | 71.0 MB |
| `CraneliftPrecompiled` | Large | 4,851 KB | 9.4 ms (6.7–12.5) | 14 µs | 2.2 MB |
| `PulleyOnDevice` | Large | 2,693 KB | 742 ms (731–767) | 8 µs | 65.8 MB |
| `PulleyPrecompiled` | Large | 4,018 KB | 3.2 ms (1.5–3.8) | 23 µs | Too small to measure |

The app itself took 206–288 ms to start before any agent code ran, and used 145–148 MB before the agent loaded. Neither depends on the mode.

"Too small to measure" is because memory is counted as the rise in the app's peak, and the app's own peak from starting up hides anything smaller than what it had released by then. Those rows read as 0.0 MB in most runs, and never more than 2.1 MB.

### Workloads

| Mode | Agent | CPU workload, CPU time | CPU workload, elapsed | CPU time during 1 s of waiting |
|---|---|---:|---:|---:|
| `CraneliftOnDevice` | Hello | 214 ms | 214 ms | 1.1 ms |
| `CraneliftPrecompiled` | Hello | 216 ms | 216 ms | 1.2 ms |
| `PulleyOnDevice` | Hello | 1,272 ms | 1,272 ms | 9.8 ms |
| `PulleyPrecompiled` | Hello | 1,278 ms | 1,278 ms | 9.6 ms |
| `CraneliftOnDevice` | Large | 186 ms | 186 ms | 1.1 ms |
| `CraneliftPrecompiled` | Large | 213 ms | 213 ms | 1.2 ms |
| `PulleyOnDevice` | Large | 1,253 ms | 1,253 ms | 10.0 ms |
| `PulleyPrecompiled` | Large | 1,279 ms | 1,279 ms | 9.8 ms |

### What the numbers show

- **Compiling on the device is the expensive step:** for the large agent, it took about 0.7 s and 66–71 MB. Loading compiled code took under 10 ms and too little memory to measure well.
- **Compiling to Pulley bytecode costs about the same as compiling to machine code:** 742 ms and 65.8 MB, against 693 ms and 71.0 MB.
- **Pulley is about 6 times slower on CPU-heavy work:** 1,278 ms against 216 ms. That's on this one workload, and it matches what the Android test found on an emulator.
- **Pulley costs little while waiting:** it used about 8 times as much CPU as Cranelift, but that's only about 10 ms per second of waiting.
- **Precompiled files are larger:** the 2,693 KB agent became 4,851 KB of machine code or 4,018 KB of Pulley bytecode.

### Compile once

The [draft report](../../docs/feasibility-iphone.md#how-agents-should-run-on-iphone) recommends compiling each agent once on the iPhone and saving the result. The same run measured that flow: one process compiles, saves and loads the agent, and the next process only loads the saved file. These figures are for the large agent, with the precompiled modes alongside for comparison:

| Mode | Saved or loaded file | Agent start (range) | Memory added | CPU workload, CPU time |
|---|---:|---:|---:|---:|
| `CraneliftCompileFirst` | 4,851 KB | 704 ms (685–733) | 70.8 MB | 186 ms |
| `CraneliftCompileAgain` | 4,851 KB | 2.8 ms (0.8–3.9) | 2.2 MB | 216 ms |
| `CraneliftPrecompiled` | 4,851 KB | 9.4 ms (6.7–12.5) | 2.2 MB | 213 ms |
| `PulleyCompileFirst` | 4,018 KB | 749 ms (718–780) | 65.7 MB | 1,251 ms |
| `PulleyCompileAgain` | 4,018 KB | 1.5 ms (0.4–2.0) | Too small to measure | 1,275 ms |
| `PulleyPrecompiled` | 4,018 KB | 3.2 ms (1.5–3.8) | Too small to measure | 1,279 ms |

- **It works in the simulator:** all 240 runs passed, and each `CompileAgain` run loaded a file that an earlier process had saved.
- **Later starts match build-time precompiling:** loading the saved Pulley bytecode took 1.5 ms, against 3.2 ms for bytecode compiled at build time.
- **The cost is one slow first start:** about 0.75 s and 66 MB in the simulator, and about 4 MB of storage for the large agent.
- **Only the Pulley rows matter for an iPhone:** it won't run the machine code that the Cranelift rows load.

This doesn't cover every bad file. Wasmtime doesn't check the code inside a saved file, so changing a byte of it wouldn't be detected, and the design relies on nothing else being able to write to the app's private storage. Upgrading the app or Wasmtime also wasn't tested. This test gives each build its own file names, so a new build would compile again.

### Limits of these measurements

- **Simulator speed doesn't predict iPhone speed:** a simulated app runs straight on the Mac's processor, with no thermal limits, so an iPhone's numbers could be much worse. The ratios may also change.
- **An iPhone's memory limit isn't tested:** an iPhone ends an app that uses too much memory, and the simulator doesn't. The 66 MB used to compile could matter there.
- **Battery isn't measured:** the simulator has no battery, so CPU time is the only related figure here. It isn't a battery estimate.
- **The large agent is synthetic:** its size is a rough choice, and most of its code is generated functions that never run. A precompiled agent that runs all of its code would use more memory than this.
- **Agent memory is small:** every agent uses one 64 KB page of memory, while a real agent would use more.
- **Waiting is simulated:** the host sleeps instead of using a network, so this doesn't include any network or TLS work.
- **Cold start isn't a first start:** each run uses a new process, but the app and agent files are probably already in the Mac's cache.
- **Warm start is minimal:** it creates a new instance and calls one small function, and doesn't touch the agent's memory.
- **Memory is the peak resident size:** it includes pages shared with other processes, so it can overstate what the app alone costs, and it can't show small amounts.

### How to repeat them

With a built app, from the repository root:

```bash
ios/feasibility/measure.sh ios/feasibility/results/my-simulator.csv 15
```

The output file must not already exist. Avoid heavy work on the Mac while it runs. By default, this runs all eight modes in the "iPhone 17" simulator, which took about 21 minutes here.

To use another simulator, set `DEVICE` to its name. To run only some modes, set `MODES`, and keep each `CompileAgain` mode after its `CompileFirst` mode:

```bash
MODES="PulleyCompileFirst PulleyCompileAgain" ios/feasibility/measure.sh ios/feasibility/results/my-simulator.csv 15
```

To print the table again from a results file:

```bash
ios/feasibility/measure.sh --summary ios/feasibility/results/my-simulator.csv
```

The script installs the app afresh, then discards one launch that extracts the agent files. Each repeat then runs every mode and agent in turn, so slow changes affect them all equally. Each run is a new process, which does the following:

1. **App start:** records the time from process start until the app's own code is running.
2. **Settling:** waits 2 seconds so that drawing the first screen isn't counted as agent memory. This wait isn't part of any timing, so agents don't compete with app startup here as they would in real use.
3. **Agent cold start:** creates the engine, loads the agent from a file, makes the first instance and calls `run`.
4. **Warm start:** runs a new instance and `run` 101 times, and keeps the median.
5. **CPU workload:** hashes all of the agent's memory 10,000 times, and checks the result so that every mode must do the same work.
6. **Waiting:** runs 10 waits of 100 ms, with a little work after each one.
7. **Memory:** subtracts the peak resident size before the agent loaded from the peak at the end.

CPU time is measured with `CLOCK_THREAD_CPUTIME_ID`.

## Tested versions

| Tool | Version |
|---|---|
| Host | Mac mini with an Apple M4, macOS 27.2.1 |
| Rust | 1.98.1 |
| Wasmtime | 50.0.1 |
| Xcode | 27.2 |
| Swift | 6.4.2 |
| iPhone SDK and simulator | iOS 27.2, minimum iOS 16.0 |

## Patches and workarounds

No Wasmtime patches were needed. The build uses these settings:

- **No default Wasmtime features:** it enables only `component-model`, `pulley`, `runtime` and `std`, and adds `cranelift` through this library's `compiler` feature.
- **Precompiling at build time:** `rust/build.rs` compiles each component for the target CPU and for Pulley. This has only been tested on an Apple Silicon host.
- **Embedded test agents:** the library contains the agent files and extracts them to private storage on first launch, which keeps the build simple. A real app wouldn't ship agents this way.
- **No Xcode project:** `build.sh` calls `cargo` and `swiftc` directly, and writes the app bundle itself, which keeps this test small.
- **A C interface:** Swift reaches the library through three C functions and a [bridging header](app/Bridge.h).
- **An ad hoc signature:** the simulator accepts one, so the simulator build needs no developer account. The iPhone build is left unsigned.
- **A set minimum iOS:** `build.sh` sets `IPHONEOS_DEPLOYMENT_TARGET`, because Rust's default is older than the Swift app's and the linker warns when they differ.
- **A wait before scripted runs:** the app waits 2 seconds before a scripted run. `simctl` reports a failure if the app has already exited when it looks for it.

## Set up

You need a Mac with [Xcode](https://developer.apple.com/xcode/) and its iPhone simulator. Xcode can download the simulator with:

```bash
xcodebuild -downloadPlatform iOS
```

Add the Rust targets:

```bash
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
```

## Build

From the repository root:

```bash
ios/feasibility/build.sh
```

This writes three copies of the app to `ios/feasibility/build/`: `simulator`, `iphone` and `iphone-interpreter`, which has no compiler in it.

## Run in a simulator

```bash
xcrun simctl bootstatus "iPhone 17" -b
```

```bash
xcrun simctl install "iPhone 17" ios/feasibility/build/simulator/HabitatFeasibility.app
```

```bash
xcrun simctl launch --console "iPhone 17" io.github.kashmithnisakya.habitat.feasibility checks
```

It should print eleven lines that start with `PASS`, and no lines that start with `FAIL`:

```text
PASS CraneliftOnDevice: run(20)=41, host called, trap caught, load 37799 us, run 124 us
PASS CraneliftPrecompiled: run(20)=41, host called, trap caught, load 125 us, run 16 us
PASS PulleyOnDevice: run(20)=41, host called, trap caught, load 2600 us, run 212 us
PASS PulleyPrecompiled: run(20)=41, host called, trap caught, load 47 us, run 11 us
PASS CraneliftCompileFirst: run(20)=41, host called, trap caught, load 811 us, run 16 us
PASS CraneliftCompileAgain: run(20)=41, host called, trap caught, load 37 us, run 10 us
PASS PulleyCompileFirst: run(20)=41, host called, trap caught, load 947 us, run 14 us
PASS PulleyCompileAgain: run(20)=41, host called, trap caught, load 38 us, run 10 us
PASS BadSavedFiles: machine code and cut-short file rejected by the interpreter
PASS PulleyTimeLimit: a guest that won't stop was stopped after 240 ms, with a limit of 200 ms
PASS SwiftRuntime: errors and memory management still work
```

Opening the app from the simulator's home screen shows the same report.

## Check without machine code

```bash
ios/feasibility/check-no-machine-code.sh
```

This builds the checks for the Mac, signs them with the hardened runtime and no entitlements, and runs each one in a process of its own. It should end like this:

```text
KILLED CraneliftOnDevice: by signal 9
FAIL CraneliftPrecompiled: failed to load code for: …/Hello-native-1796238670: unable to make memory executable: failed to make memory executable: Permission denied (os error 13)
PASS PulleyOnDevice: run(20)=41, host called, trap caught, load 1764 us, run 61 us
PASS PulleyPrecompiled: run(20)=41, host called, trap caught, load 126 us, run 30 us
FAIL CraneliftCompileFirst: failed to load code for: …/Hello-saved-native-1796238670: unable to make memory executable: failed to make memory executable: Permission denied (os error 13)
FAIL CraneliftCompileAgain: failed to load code for: …/Hello-saved-native-1796238670: unable to make memory executable: failed to make memory executable: Permission denied (os error 13)
PASS PulleyCompileFirst: run(20)=41, host called, trap caught, load 1483 us, run 39 us
PASS PulleyCompileAgain: run(20)=41, host called, trap caught, load 91 us, run 30 us
PASS BadSavedFiles: machine code and cut-short file rejected by the interpreter
PASS PulleyTimeLimit: a guest that won't stop was stopped after 219 ms, with a limit of 200 ms
==> As predicted: the interpreter needs no executable memory, and machine code was refused
```

The script fails if a Pulley check doesn't pass, or if a Cranelift mode does. A Cranelift mode passing would mean that macOS didn't apply the rule, so the run would show nothing.

## Run on an iPhone

**This hasn't been tried.** `build/iphone/HabitatFeasibility.app` is unsigned, and an iPhone won't install it until it's signed with a development certificate and a provisioning profile, which need an Apple developer account. After that, `xcrun devicectl` can install it and start it with `checks`, in place of `simctl`. The exact steps need working out on the first real run, and `measure.sh` would need the same change.

On an iPhone, every Cranelift mode is expected to fail or to end the app, as on the Mac with machine code refused. A script that runs the modes one at a time, as `check-no-machine-code.sh` does, is the safe way to see that.

## Remove it

Delete this folder once [#40](https://github.com/kashmithnisakya/habitat/issues/40) is closed.
