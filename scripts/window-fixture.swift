// Synthetic macOS window for the opt-in visual privacy drill. No screen reads.
import AppKit

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
guard CommandLine.arguments.count == 2, let display = NSScreen.main else { exit(2) }

func panel(_ title: String, _ bounds: NSRect, _ color: NSColor) -> NSWindow {
    let window = NSWindow(contentRect: bounds, styleMask: [.titled], backing: .buffered, defer: false)
    window.title = title
    window.backgroundColor = color
    window.isReleasedWhenClosed = false
    window.ignoresMouseEvents = true
    return window
}

let bounds = NSRect(x: display.visibleFrame.midX - 400, y: display.visibleFrame.midY - 250,
                    width: 800, height: 500)
let source = panel(CommandLine.arguments[1], bounds, .red)
let region = NSView(frame: NSRect(x: 0, y: 0, width: 400, height: 500))
region.wantsLayer = true
region.layer!.backgroundColor = NSColor.green.cgColor
source.contentView!.addSubview(region)
source.orderFrontRegardless()
source.display()

// Cover the selected green area with a separate blue window and place a
// matching decoy on every other display. None may enter the saved crop.
let excluded = NSScreen.screens.map { screen in
    let rect = NSRect(x: screen.visibleFrame.midX - 400, y: screen.visibleFrame.midY - 250,
                      width: 390, height: 480)
    let window = panel("Omni exclusion check", rect, .blue)
    window.level = .floating
    window.orderFrontRegardless()
    window.display()
    return window
}
print("ready", excluded.count)
fflush(stdout)
DispatchQueue.global().async {
    _ = readLine()
    DispatchQueue.main.sync {
        source.close()
        excluded.forEach { $0.close() }
        exit(0)
    }
}
app.run()
