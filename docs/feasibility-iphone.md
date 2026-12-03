# iPhone feasibility report

**Status: draft.** Nothing here comes from a real iPhone, and Wasmtime hasn't been tried next to Flutter. [#40](https://github.com/kashmithnisakya/habitat/issues/40) stays open until the [remaining tests](#before-this-report-is-final) are done, and [decision 0008](decisions/0008-flutter-phone-app.md) stays **Proposed** until then.

## Decision

**Continue with Wasmtime's Pulley interpreter on iPhone. Don't plan the App Store release until Apple has answered whether agents that users install are allowed.**

The technical side looks possible. Wasmtime builds for iPhone with no patches, the interpreter ran every check in an iPhone simulator, and it kept working on a Mac that was set to refuse machine code the way an iPhone does. The rules are the larger risk: Apple's text neither names WebAssembly nor rules it out, and [our reading](#app-store-rules) can't settle it.

These results would reopen the decision:

| Result | What it would mean |
|---|---|
| Apple says agents that users install aren't allowed | iPhone can't be in the first version through the App Store. [Decision 0007](decisions/0007-supported-platforms.md), [decision 0008](decisions/0008-flutter-phone-app.md) and the [definition of done](roadmap.md) need changing |
| The interpreter crashes or is blocked on a real iPhone | There's no fallback on iPhone, as machine code can't run there |
| Compiling a typical agent on an iPhone takes too long, or the system ends the app for using too much memory | Compile on a computer we trust and sign the result, which adds a builder that Habitat doesn't otherwise need |
| Wasmtime and Flutter interfere in one process | Separate Kotlin and SwiftUI apps over the same bindings, as decision 0008 says. iPhone apps generally can't start a second process |
| The interpreter is too slow for real agents | Agents on iPhone are limited to work that mostly waits, such as calling a model |

## Evidence

| Question | Result so far | Still needed |
|---|---|---|
| Does Wasmtime build for iPhone? | Yes, for `aarch64-apple-ios` and the simulator, with no patches | Nothing |
| Can it run a component inside an iPhone app? | Yes in a simulator, in all eight modes, called from Swift | Real iPhone |
| Does the interpreter work where machine code is refused? | Yes on a Mac with that rule switched on. Machine code was refused there in all four modes that use it | Real iPhone |
| Do Habitat's time limits work under the interpreter? | Yes. A guest that won't stop was stopped 219 ms into a 200 ms limit, with machine code refused | Real iPhone |
| Do Habitat's real agents and attack tests pass on the interpreter? | Yes, on computers. [The backend](architecture.md#backends) can run agents on it, and CI runs every test that way | Real iPhone |
| Does the interpreter need a compiler in the app? | No. A build with no compiler runs Pulley bytecode, and is about 8 MB smaller, at 4.7 MB against 12.4 MB | A decision on [how agents get compiled](#how-agents-should-run-on-iphone) |
| Does Habitat's real core build for iPhone? | Yes. The core, the broker and the Wasmtime backend build, and CI keeps them building. The broker has no keystore there yet, so no secrets | A keystore from [#34](https://github.com/kashmithnisakya/habitat/issues/34) |
| What does it cost? | [Measured in a simulator](#costs) | Real iPhone, memory limit, battery |
| Does the App Store allow it? | [Not answered](#app-store-rules) | An answer from Apple |
| Does it fit iPhone's background limits? | [On paper](#background-limits). Nothing was run | [#35](https://github.com/kashmithnisakya/habitat/issues/35) |
| Does Wasmtime work next to Flutter? | Not tested on either phone | Real phones |

The [feasibility README](../ios/feasibility/README.md) has the test app, the full tables, the method and the limits of these results.

### Where machine code is refused

An iPhone only runs machine code that Apple has signed, so an app can't run code it has compiled itself. The simulator can't show this, because it lets apps do exactly that. So the same checks also ran on a Mac, signed with the hardened runtime and no entitlements, which makes macOS apply the same kind of rule:

| Mode | Result with the rule on |
|---|---|
| Pulley, compiled on the device | Pass |
| Pulley, precompiled | Pass |
| Pulley, compiled once and loaded again | Pass |
| Cranelift, compiled on the device | macOS killed the program |
| Cranelift, precompiled, or compiled once and loaded again | Refused with "unable to make memory executable" |

Two things follow:

- **Cranelift can stay in the app as a compiler.** Turning WebAssembly into Pulley bytecode needs no executable memory, so an iPhone app can compile an agent itself, as the Android plan does.
- **The app must never try machine code on iPhone.** One mode wasn't refused with an error. The whole program was killed. So the real backend chooses Pulley there, and refuses machine code instead of trying it.

The same run also checked the time limit. Habitat's real backend stops an agent with Wasmtime's epoch interruption, which has to be compiled into the agent's code, so it could have behaved differently in Pulley bytecode. It didn't: a guest that won't stop was stopped 219 ms into a 200 ms limit, with the clock checked every 50 ms as the real backend does.

This is a Mac standing in for an iPhone. It shows that the interpreter needs nothing an iPhone forbids, as far as this rule goes, and it doesn't show how an iPhone behaves.

### Costs

These figures are for a generated 2.7 MB test agent in an iPhone 17 simulator, and each is the median of 15 runs. Only the Pulley rows can happen on an iPhone:

| Mode | Time to start | Memory added | CPU-heavy task |
|---|---:|---:|---:|
| Pulley, compiled on the device | 742 ms | 65.8 MB | 1,253 ms |
| Pulley, precompiled | 3.2 ms | Too small to measure | 1,279 ms |
| Pulley, compiled once and loaded again | 1.5 ms | Too small to measure | 1,275 ms |
| Cranelift, compiled on the device | 693 ms | 71.0 MB | 186 ms |
| Cranelift, precompiled | 9.4 ms | 2.2 MB | 213 ms |

- **Compiling is the expensive step:** it took about 0.7 s and 66 MB. Loading compiled bytecode took a few milliseconds.
- **The interpreter is about 6 times slower on CPU-heavy work:** this comes from one workload, and it matches the Android test. The [architecture](architecture.md#platform-support) says roughly 10 times, which should be checked against a real iPhone before it's changed.
- **Waiting costs little:** Pulley used about 10 ms of CPU per second of waiting. An agent that mostly waits for a model would spend its time there.
- **Leaving the compiler out saves about 8 MB:** the test app is 12.4 MB with Cranelift and 4.7 MB without, not counting the test agents inside it.

The [feasibility README](../ios/feasibility/README.md#measurements) has the full tables, the method and the limits of these numbers. The most important limit is that a simulated app runs straight on the Mac's processor, so an iPhone could be much slower. An iPhone also ends an app that uses too much memory, which the simulator doesn't, so the 66 MB used to compile needs testing there.

## How agents should run on iPhone

**Recommendation:** the same flow as [Android](feasibility-android.md#how-agents-should-run-on-android), with Pulley in place of machine code. Packages contain WebAssembly. The iPhone compiles an agent once to Pulley bytecode, when it's installed, and saves the result in the app's private storage. Later starts load the saved bytecode.

| Option | Security | Cost |
|---|---|---|
| **Compile once on the iPhone** (recommended) | Wasmtime validates the WebAssembly, and only our app writes the saved bytecode | One slow first start, of about 0.75 s and 66 MB in the simulator, then starts of a few milliseconds. The app carries about 8 MB of compiler |
| Compile on the iPhone every time | Same | A slow start every time |
| Ship an app with no compiler, and download precompiled bytecode | Wasmtime doesn't validate precompiled code, so a bad file could escape the sandbox | A smaller app and fast starts, but it needs a builder we trust, and signing |

Agent packages are untrusted, so loading precompiled code from them would break our [security rules](../AGENTS.md#security-rules). That rules out the third option unless Habitat runs a trusted builder.

The backend already selects Pulley on iPhone, and every test in the workspace also runs on the interpreter in CI, including the attack tests. The limits on compiling hold for Pulley bytecode too: on a Mac, [compiling to it cost about the same](compile-costs.md#on-the-interpreter) as compiling to machine code. One thing still has to change in the real code:

- **Saved bytecode needs protecting,** as on Android. The interpreter rejected machine code and a file that was cut short, but Wasmtime doesn't check the code inside a saved file.

## App Store rules

These were checked on 3 December 2026, against guidelines that Apple last updated on 16 October 2026. They can change, and this is our reading of them, not legal advice or a ruling from Apple.

**The developer agreement allows downloaded interpreted code, with conditions.** [Section 3.3.1(B)](https://developer.apple.com/support/terms/apple-developer-program-license-agreement/) says:

> Except as set forth in the next paragraph, an Application may not download or install executable code. Interpreted code may be downloaded to an Application but only so long as such code: (a) does not change the primary purpose of the Application by providing features or functionality that are inconsistent with the intended and advertised purpose of the Application (b) does not bypass signing, sandbox, or other security features of the OS; and (c) for Applications distributed on the App Store, does not create a store or storefront for other Applications.

Agents under Pulley are interpreted code. Running agents is Habitat's advertised purpose, agents stay inside the app's sandbox and Habitat's own, and Habitat has no store. An agent catalogue inside the app would run into (c).

**The review guidelines are stricter, and don't mention WebAssembly.** [Guideline 2.5.2](https://developer.apple.com/app-store/review/guidelines/) says that apps may not "download, install, or execute code which introduces or changes features or functionality of the app". Guideline 4.7 is the exception, and it names what it covers:

> Apps may offer certain software that is not embedded in the binary, specifically HTML5 and JavaScript mini apps and mini games, streaming games, chatbots, and plug-ins. Additionally, retro game console and PC emulator apps can offer to download games.

The words WebAssembly, interpreter and virtual machine appear nowhere in the guidelines. An agent is closest to a plug-in or a chatbot, and nothing says whether Apple would agree.

**If 4.7 is the route, its conditions shape the app:**

| Rule | What it says | What it means for Habitat |
|---|---|---|
| 4.7.1 | Software must follow the privacy guidelines, and the app must filter objectionable material, take reports and block abusive users | Agents come from anywhere, so the app would need a way to report and remove one |
| 4.7.2 | "Your app may not extend or expose native platform APIs or technologies to the software without prior permission from Apple" | Agents get no platform API directly, but the broker gives them the network and a file picker. Apple could count that |
| 4.7.3 | "Your app may not share data or privacy permissions to any individual software offered in your app without explicit user consent in each instance" | This is what approvals are for. A grant that lasts until it's revoked may not count as consent in each instance |
| 4.7.4 | "You must provide an index of software and metadata available in your app. It must include universal links that lead to all of the software offered in your app" | Habitat installs any package the user has. An index assumes a known list, which Habitat doesn't have and which 3.3.1(B)(c) discourages |
| 4.7.5 | The app must show which software exceeds its age rating, and restrict access by age | An agent's content isn't known in advance |

**Only Apple can answer this.** The text doesn't rule Habitat out and doesn't clearly allow it. The cheapest way to find out is to ask before building the app: through App Review's contact form with a developer account, or by submitting an early build to TestFlight's review. Ways to distribute outside the App Store in some regions weren't looked at.

## Background limits

Habitat's agents are event-based: a run starts for one event, saves its state and exits. This was read against Apple's [Background Tasks](https://developer.apple.com/documentation/backgroundtasks) documentation, and nothing was run.

- **Short wake-ups exist, on the system's schedule.** An app refresh task is "a short task typically used to refresh content", and the documentation gives it no length. The app asks, and the system decides when.
- **Longer work only runs on an idle iPhone.** A processing task "can run for minutes", but "processing tasks run only when the device is idle", and "the system terminates any background processing tasks running when the user starts using the device".
- **Being stopped is normal.** The system calls a handler "shortly before the task's background time expires". That maps onto `Supervisor::shut_down`, and a run that's killed anyway is already recorded as interrupted, with the last saved state kept.

This fits the design, with three consequences for [#35](https://github.com/kashmithnisakya/habitat/issues/35):

- **Scheduled runs are best effort on iPhone.** An agent can't count on waking at a set time.
- **Background runs can't ask the user anything.** A request that needs approval has to be denied or left waiting, which the broker already does when nobody's there to ask.
- **Compiling belongs in the foreground.** It's the slowest and most memory-hungry step, so it should happen at install, while the user is looking at the app.

## Habitat's own code

CI checks the real crates for `aarch64-apple-ios` on every pull request, and for Android as well:

| Crate | Result |
|---|---|
| `habitat-core` | Builds |
| `habitat-backend-wasm` | Builds, and selects the interpreter on iPhone |
| `habitat-broker` | Builds, without a keystore |

The broker first failed to build, because the `keyring` library's Apple store refuses to compile for iPhone as the desktop uses it. [Decision 0008](decisions/0008-flutter-phone-app.md) keeps the keystore in the Swift layer, so the phone build now leaves the desktop keystore out, as the Android build already did. Until [#34](https://github.com/kashmithnisakya/habitat/issues/34) adds a phone keystore, the broker has nowhere to keep a secret on a phone, so there are none.

Building isn't running. None of this code has run on an iPhone.

## Decision records

| Record | Evidence so far | Proposed outcome |
|---|---|---|
| [0007: Supported platforms](decisions/0007-supported-platforms.md) | The interpreter works in a simulator and where machine code is refused. App Store rules are checked, and don't answer the question | Stays Proposed until Apple answers |
| [0008: Flutter for the phone app](decisions/0008-flutter-phone-app.md) | Nothing new. Wasmtime wasn't tried next to Flutter | Stays Proposed |

## Before this report is final

- [ ] Run the [test app](../ios/feasibility/README.md) on a real iPhone. It needs signing with a developer account, which hasn't been tried.
- [ ] Repeat the measurements on a real iPhone, including memory against the system's limit, and battery use.
- [ ] Get an answer from Apple on whether agents that users install are allowed, and under which rule.
- [ ] Run Wasmtime next to Flutter on a real iPhone and a real Android phone, and measure the memory it adds.
- [x] Measure the limits on compiling again for Pulley bytecode. This was done [on a Mac](compile-costs.md#on-the-interpreter), and an iPhone would be slower.
- [ ] Update this report with those results, and state the final decision.
