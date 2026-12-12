import AppKit
import Darwin
import InputMethodKit

// Ignore SIGPIPE globally so socket disconnects never terminate the input method server.
signal(SIGPIPE, SIG_IGN)

let bundle = Bundle.main
let connectionName = (bundle.object(forInfoDictionaryKey: "InputMethodConnectionName") as? String)
    ?? "CKK_1_Connection"
let bundleID = bundle.bundleIdentifier ?? "net.uneu.inputmethod.CKK"

guard let server = IMKServer(name: connectionName, bundleIdentifier: bundleID) else {
    NSLog("CKK: Failed to create IMKServer (connection=%@, bundle=%@)", connectionName, bundleID)
    exit(1)
}

// Keep strong reference to IMKServer for process lifetime.
withExtendedLifetime(server) {
    CkkClient.shared.warmUpAsync()
    let app = NSApplication.shared
    app.setActivationPolicy(.prohibited)
    app.run()
}
