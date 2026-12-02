// Throwaway app for the iPhone feasibility test. It isn't the real Habitat app.
//
//   No arguments              Runs every check and shows the report on screen.
//   checks                    Runs every check, prints the report and exits.
//   measure <mode> <guest>    Runs one measurement, prints its row and exits.

import Darwin
import UIKit

/// How long a scripted run waits before it starts, so that drawing the first screen isn't counted
/// as agent memory. It isn't part of any timing.
let settlingSeconds = 2.0

/// What a script asked for. It's empty when a person opened the app.
let scriptedArguments = Array(CommandLine.arguments.dropFirst())

/// Milliseconds since this process started, or -1 if the system won't say.
func millisecondsSinceProcessStart() -> Int64 {
    var info = kinfo_proc()
    var size = MemoryLayout<kinfo_proc>.stride
    var name: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_PID, getpid()]
    guard sysctl(&name, UInt32(name.count), &info, &size, nil, 0) == 0 else { return -1 }
    let started = info.kp_proc.p_starttime
    var now = timeval()
    gettimeofday(&now, nil)
    let seconds = Int64(now.tv_sec) - Int64(started.tv_sec)
    let microseconds = Int64(now.tv_usec) - Int64(started.tv_usec)
    return seconds * 1000 + microseconds / 1000
}

/// A folder in the app's private storage, which only this app can read or write.
func storageFolder() -> String {
    let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
    return base.appendingPathComponent("feasibility").path
}

/// Takes the text that a Rust function returned, and frees Rust's copy.
func takeText(_ text: UnsafeMutablePointer<CChar>?) -> String {
    guard let text else { return "FAIL the library returned nothing" }
    defer { habitat_feasibility_free(text) }
    return String(cString: text)
}

func printAndFlush(_ text: String) {
    print(text)
    fflush(stdout)
}

/// Checks that Swift still catches its own errors after Wasmtime has handled a trap.
func swiftStillWorks() -> String {
    struct Problem: Error {}
    func fail() throws { throw Problem() }
    do {
        try fail()
        return "FAIL SwiftRuntime: an error wasn't thrown"
    } catch {
        let numbers = (0..<10_000).map { $0 * 2 }
        return numbers.reduce(0, +) == 99_990_000
            ? "PASS SwiftRuntime: errors and memory management still work"
            : "FAIL SwiftRuntime: wrong sum"
    }
}

func runChecks() -> String {
    takeText(habitat_feasibility_run_checks(storageFolder())) + "\n" + swiftStillWorks()
}

final class ReportController: UIViewController {
    private let report = UITextView()

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        report.isEditable = false
        report.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
        report.text = scriptedArguments.isEmpty ? "Running the checks…" : "Running for a script…"
        report.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(report)
        let safe = view.safeAreaLayoutGuide
        NSLayoutConstraint.activate([
            report.topAnchor.constraint(equalTo: safe.topAnchor),
            report.bottomAnchor.constraint(equalTo: safe.bottomAnchor),
            report.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: 8),
            report.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -8),
        ])
        // A scripted run does its own work, and nothing else may run beside a measurement.
        guard scriptedArguments.isEmpty else { return }
        DispatchQueue.global(qos: .userInitiated).async {
            let text = runChecks()
            printAndFlush(text)
            DispatchQueue.main.async { self.report.text = text }
        }
    }
}

@objc(SceneDelegate)
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(
        _ scene: UIScene, willConnectTo session: UISceneSession,
        options connectionOptions: UIScene.ConnectionOptions
    ) {
        guard let scene = scene as? UIWindowScene else { return }
        let window = UIWindow(windowScene: scene)
        window.rootViewController = ReportController()
        window.makeKeyAndVisible()
        self.window = window
    }
}

@objc(AppDelegate)
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(
        _ application: UIApplication,
        didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil
    ) -> Bool {
        let appMilliseconds = millisecondsSinceProcessStart()
        let arguments = scriptedArguments
        guard let command = arguments.first else { return true }

        // A scripted run. The work stays off the main thread, as it would in the real app. It
        // waits first in every case, because the tool that starts the app reports a failure if
        // the app has already exited by the time it looks for it.
        DispatchQueue.global(qos: .userInitiated).async {
            Thread.sleep(forTimeInterval: settlingSeconds)
            switch command {
            case "checks":
                let report = runChecks()
                printAndFlush(report)
                exit(report.contains("FAIL ") ? 1 : 0)
            case "measure" where arguments.count == 3:
                let row = takeText(
                    habitat_feasibility_measure(
                        storageFolder(), arguments[1], arguments[2], appMilliseconds))
                printAndFlush(row)
                exit(row.hasPrefix("MEASURE,") ? 0 : 1)
            default:
                printAndFlush("FAIL unknown arguments: \(arguments.joined(separator: " "))")
                exit(2)
            }
        }
        return true
    }

    func application(
        _ application: UIApplication, configurationForConnecting session: UISceneSession,
        options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        let configuration = UISceneConfiguration(name: "Default", sessionRole: session.role)
        configuration.delegateClass = SceneDelegate.self
        return configuration
    }
}

UIApplicationMain(CommandLine.argc, CommandLine.unsafeArgv, nil, NSStringFromClass(AppDelegate.self))
