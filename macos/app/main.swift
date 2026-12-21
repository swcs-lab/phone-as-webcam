import AppKit
import Darwin
import Foundation

// Writing a control command to a host that exited a moment ago must surface as
// a thrown error from FileHandle.write, never kill the app with SIGPIPE.
signal(SIGPIPE, SIG_IGN)

let application = NSApplication.shared
let appDelegate = AppDelegate()
application.delegate = appDelegate
application.setActivationPolicy(.regular)
application.run()
