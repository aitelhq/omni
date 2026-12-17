#if DEBUG && targetEnvironment(simulator)
import Foundation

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
            let source = Source(device: "Fixture", rate: 24000, channels: 1, conversion: "PCM16")
            try client.start(source: source)
            client.pause()
            do {
                try client.push(pcm: Data(count: 960))
                fatalError("Accepted paused input")
            } catch {}
            try client.resume(source: source)
            for n in 0..<12 { try client.push(pcm: Data(repeating: UInt8(n), count: 960)) }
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
#endif
