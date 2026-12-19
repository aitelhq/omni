#if DEBUG && targetEnvironment(simulator)
import AVFoundation

func syntheticUpload() -> Bool {
    let dir = URL.documentsDirectory
    let input = dir.appending(path: "fixture.json")
    guard let data = try? Data(contentsOf: input) else { return false }
    Task.detached {
      do {
        let config = try JSONDecoder().decode([String: String].self, from: data)
        try FileManager.default.removeItem(at: input)
        let client = try Capture(settings: Settings(directory: dir.appending(path: "synthetic-" + UUID(uuidString: config["run"]!)!.uuidString).path,
            endpoint: config["url"]!, token: config["token"]!, caPem: config["pem"]!, capacity: 1000000))
        defer { client.shutdown() }
        let receipt = dir.appending(path: "receipt")
        if config["phase"] == "offline" {
            let source = Source(device: "Fixture", rate: 24000, channels: 1, conversion: "f32 to s16le")
            try await checkInterruptions(client)
            try client.start(source: source)
            let format = AVAudioFormat(standardFormatWithSampleRate: 24000, channels: 1)!
            let retired = AudioTap(client: client, format: format)
            retired.invalidate()
            client.pause()
            do {
                try client.push(pcm: Data(count: 960))
                fatalError("Accepted paused input")
            } catch {}
            try client.resume(source: source)
            let active = AudioTap(client: client, format: format)
            let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 480)!
            buffer.frameLength = 480
            for n in 0..<12 {
                let value = Float(n * 257) / 32768
                buffer.floatChannelData![0].update(repeating: value, count: 480)
                try retired.submit(buffer)
                try active.submit(buffer)
            }
            active.invalidate()
            try active.submit(buffer)
            client.stop()
            for _ in 0..<300 {
                let status = client.status()
                if status.offline && status.queued == 0 && status.pendingBytes == 11520 && status.acknowledged == 0 {
                    client.shutdown()
                    try "offline".write(to: receipt, atomically: true, encoding: .utf8)
                    return
                }
                try await Task.sleep(for: .milliseconds(50))
            }
            fatalError("Expected encrypted backlog")
        }
        if config["phase"] == "stranded" {
            for _ in 0..<200 {
                let s = client.status()
                if s.offline && s.pendingBytes == 11520 && s.acknowledged == 0 && !s.active && s.lostUs == 0 {
                    try "stranded".write(to: receipt, atomically: true, encoding: .utf8)
                    // The harness terminates this process with a live backlog.
                    try await Task.sleep(for: .seconds(60))
                    return
                }
                try await Task.sleep(for: .milliseconds(50))
            }
            fatalError("Expected an offline queue after relaunch")
        }
        for _ in 0..<200 {
            let status = client.status()
            if status.acknowledged == 12 && status.pendingBytes == 0 && !status.active {
                try status.recording!.write(to: receipt, atomically: true, encoding: .utf8)
                return
            }
            try await Task.sleep(for: .milliseconds(50))
        }
        fatalError("Synthetic upload timed out")
      } catch { fatalError("Fixture failed \(error)") }
    }
    return true
}
@MainActor
private func checkInterruptions(_ client: Capture) throws {
    let controller = Recorder()
    let format = AVAudioFormat(standardFormatWithSampleRate: 24000, channels: 1)!
    let source = Source(device: "Fixture", rate: 24000, channels: 1, conversion: "f32 to s16le")
    let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 480)!
    buffer.frameLength = 480
    buffer.floatChannelData![0].update(repeating: 0, count: 480)

    func notification(_ type: AVAudioSession.InterruptionType) -> Notification {
        Notification(name: AVAudioSession.interruptionNotification,
                     userInfo: [AVAudioSessionInterruptionTypeKey: NSNumber(value: type.rawValue)])
    }
    let events: [(String, () -> Void)] = [
        ("Audio session interrupted", { controller.interruption(notification(.began)) }),
        ("Microphone changed", { controller.checkInput(uid: "other", running: true, permitted: true) }),
        ("Microphone permission lost", { controller.checkInput(uid: "fixture", running: true, permitted: false) }),
        ("Audio engine stopped", { controller.checkInput(uid: "fixture", running: false, permitted: true) }),
        ("No input buffers", {
            controller.checkInput(uid: "fixture", running: true, permitted: true, now: .now + .seconds(4))
        })
    ]
    for (reason, event) in events {
        try client.resume(source: source)
        let tap = AudioTap(client: client, format: format)
        controller.attachFixture(client, tap: tap)
        controller.interruption(notification(.ended))
        precondition(controller.active && client.status().active)
        event()
        precondition(controller.phase.hasPrefix(reason))
        controller.interruption(notification(.ended))
        precondition(!controller.active && !client.status().active)
        try tap.submit(buffer)
        precondition(client.status().queued == 0 && client.status().pendingBytes == 0)
    }
}
#endif
