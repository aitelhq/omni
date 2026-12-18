import AVFoundation
import Security
import SwiftUI

private enum DeviceToken {
    static let query: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "io.aitelecom.omni.capture",
        kSecAttrAccount as String: "upload"
    ]

    static func load() -> String {
        var lookup = query
        lookup[kSecReturnData as String] = true
        var item: CFTypeRef?
        guard SecItemCopyMatching(lookup as CFDictionary, &item) == errSecSuccess,
              let data = item as? Data else { return "" }
        return String(decoding: data, as: UTF8.self)
    }

    static func save(_ value: String) throws {
        let attrs: [String: Any] = [
            kSecValueData as String: Data(value.utf8),
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        ]
        let status = SecItemUpdate(query as CFDictionary, attrs as CFDictionary)
        if status == errSecItemNotFound {
            let item = query.merging(attrs) { _, new in new }
            guard SecItemAdd(item as CFDictionary, nil) == errSecSuccess else { throw CocoaError(.fileWriteUnknown) }
        } else if status != errSecSuccess { throw CocoaError(.fileWriteUnknown) }
    }
}

@MainActor
final class Recorder: ObservableObject {
    @Published var endpoint = UserDefaults.standard.string(forKey: "endpoint") ?? "wss://"
    @Published var pem = UserDefaults.standard.string(forKey: "ca") ?? ""
    @Published var token = ""
    @Published var selected = ""
    @Published var inputs: [AVAudioSessionPortDescription] = []
    @Published var phase = "Stopped"
    @Published var route = ""
    @Published var queue = ""
    @Published var active = false
    @Published var starting = false
    @Published var paired = false

    private let audio = AVAudioSession.sharedInstance()
    private var tap: AudioTap?
    private var engine: AVAudioEngine?
    private var client: Capture?
    private var routeID: String?
    private var generation = UUID()

    func refresh() {
        if !active { try? audio.setCategory(.playAndRecord, mode: .measurement, options: [.allowBluetoothHFP]) }
        inputs = audio.availableInputs ?? []
    }

    func connect() {
        guard client == nil else { return }
        do {
            var dir = URL.applicationSupportDirectory.appending(path: "queue")
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try dir.setResourceValues(values)
            var secret = token.trimmingCharacters(in: .whitespacesAndNewlines)
            if secret.isEmpty {
                guard endpoint == UserDefaults.standard.string(forKey: "endpoint"),
                      pem == UserDefaults.standard.string(forKey: "ca") else {
                    phase = "Enter a token for this server."
                    return
                }
                secret = DeviceToken.load()
            }
            let instance = try Capture(settings: Settings(directory: dir.path, endpoint: endpoint,
                token: secret, caPem: pem, capacity: 268435456))
            try DeviceToken.save(secret)
            token = ""
            UserDefaults.standard.set(endpoint, forKey: "endpoint")
            UserDefaults.standard.set(pem, forKey: "ca")
            client = instance
            paired = true
            phase = "Ready"
        } catch { phase = "Check endpoint, certificate, token and local queue." }
    }

    func start() async {
        guard !active, !starting, let client else { return }
        starting = true
        defer { starting = false }
        let sessionID = UUID()
        generation = sessionID
        let granted = await AVAudioApplication.requestRecordPermission()
        guard sessionID == generation else { return }
        guard granted else { phase = "Microphone access denied"; return }
        do {
            try audio.setCategory(.playAndRecord, mode: .measurement, options: [.allowBluetoothHFP])
            try audio.setActive(true)
            let preferred = audio.availableInputs?.first { $0.uid == selected }
            if !selected.isEmpty && preferred == nil { throw CocoaError(.fileReadUnknown) }
            try audio.setPreferredInput(preferred)
            guard let input = audio.currentRoute.inputs.first,
                  preferred == nil || preferred?.uid == input.uid else { throw CocoaError(.fileReadUnknown) }
            routeID = input.uid
            let device = AVAudioEngine()
            let node = device.inputNode
            let fmt = node.outputFormat(forBus: 0)
            guard fmt.commonFormat == .pcmFormatFloat32, !fmt.isInterleaved,
                  fmt.sampleRate > 0, fmt.channelCount > 0 else { throw CocoaError(.fileReadUnknown) }
            let channels = Int(fmt.channelCount)
            route = "\(input.portName) · \(Int(fmt.sampleRate)) Hz · \(channels) ch · Float32 → s16le"
            let source = Source(device: input.portName, rate: UInt32(fmt.sampleRate), channels: UInt16(channels), conversion: "f32 to s16le")
            try client.start(source: source)
            engine = device
            let inputTap = AudioTap(client: client, format: fmt)
            tap = inputTap
            node.installTap(onBus: 0, bufferSize: 2048, format: fmt) { @Sendable [weak self] buffer, _ in
                do { try inputTap.submit(buffer) }
                catch {
                    Task { @MainActor in
                        if self?.generation == sessionID { self?.stop("Capture interrupted. Check the queue.") }
                    }
                }
            }
            try device.start()
            active = true
            phase = "Recording"
        } catch { stop("Input unavailable. Check the route and restart.") }
    }

    func stop(_ reason: String = "Stopped") {
        generation = UUID()
        tap?.invalidate()
        tap = nil
        engine?.inputNode.removeTap(onBus: 0)
        engine?.stop()
        engine = nil
        active = false
        if reason == "Paused" { client?.pause() } else { client?.stop() }
        routeID = nil
        try? audio.setActive(false, options: .notifyOthersOnDeactivation)
        phase = reason
    }

    func interrupt(_ reason: String) {
        guard active || starting else { return }
        stop(reason + " Resume manually.")
    }

    func interruption(_ note: Notification) {
        let raw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
        // An end notification can arrive after an explicit restart.
        guard raw != AVAudioSession.InterruptionType.ended.rawValue else { return }
        interrupt("Audio session interrupted.")
    }

    func checkInput(uid: String?, running: Bool, permitted: Bool, now: ContinuousClock.Instant = .now) {
        guard active else { return }
        if !permitted { interrupt("Microphone permission lost.") }
        else if uid == nil || uid != routeID { interrupt("Microphone changed.") }
        else if !running { interrupt("Audio engine stopped.") }
        else if tap?.stalled(at: now) == true { interrupt("No input buffers for three seconds.") }
    }

    #if DEBUG && targetEnvironment(simulator)
    func attachFixture(_ capture: Capture, tap: AudioTap) {
        client = capture
        self.tap = tap
        routeID = "fixture"
        active = true
        phase = "Recording"
    }
    #endif

    func update() {
        guard let s = client?.status() else { return }
        queue = "\(s.pendingBytes) bytes pending · \(s.acknowledged) stored · \(s.lostUs) µs lost" + (s.offline ? " · Offline" : "")
        guard active else { return }
        if s.failure != nil { interrupt("Capture queue failed."); return }
        checkInput(uid: audio.currentRoute.inputs.first?.uid, running: engine?.isRunning == true,
                   permitted: AVAudioApplication.shared.recordPermission == .granted)
    }
}

@main
struct OmniRecorder: App {
    @StateObject private var recorder = Recorder()
    var body: some Scene {
        WindowGroup {
            NavigationStack {
                Form {
                    Section("Status") {
                        Label(recorder.phase, systemImage: recorder.active ? "record.circle.fill" : "mic")
                            .foregroundStyle(recorder.active ? Color.red : Color.primary)
                        Text(recorder.route)
                        Text(recorder.queue).font(.footnote)
                    }
                    if !recorder.paired {
                        Section("Private server") {
                            TextField("wss://host/v1/upload", text: $recorder.endpoint).textInputAutocapitalization(.never).autocorrectionDisabled()
                            SecureField("Device token · blank to reuse", text: $recorder.token)
                            TextEditor(text: $recorder.pem).frame(height: 85).font(.caption.monospaced())
                            Text("Paste the trusted PEM certificate above. Pairing also resumes pending uploads.")
                            Button("Configure client") { recorder.connect() }
                        }
                    } else {
                        Section("Audio input") {
                            Picker("Microphone", selection: $recorder.selected) {
                                Text("Current route").tag("")
                                ForEach(recorder.inputs, id: \.uid) { Text($0.portName).tag($0.uid) }
                            }.disabled(recorder.active || recorder.starting)
                            Button("Refresh inputs") { recorder.refresh() }.disabled(recorder.active)
                            if recorder.active {
                                Button("Pause") { recorder.stop("Paused") }
                            } else {
                                Button(recorder.phase == "Paused" ? "Resume" : "Start recording") {
                                    Task { await recorder.start() }
                                }.disabled(recorder.starting)
                            }
                            Button("Stop", role: .destructive) { recorder.stop() }
                        }
                    }
                }
                .navigationTitle("Omni Capture")
                .onAppear {
                    #if DEBUG && targetEnvironment(simulator)
                    if syntheticUpload() { return }
                    #endif
                    recorder.refresh()
                }
                .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.interruptionNotification)
                    .receive(on: RunLoop.main)) { recorder.interruption($0) }
                .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.mediaServicesWereLostNotification)
                    .receive(on: RunLoop.main)) { _ in recorder.interrupt("Audio services unavailable.") }
                .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.mediaServicesWereResetNotification)
                    .receive(on: RunLoop.main)) { _ in recorder.interrupt("Audio services restarted.") }
                .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.routeChangeNotification).receive(on: RunLoop.main)) { _ in
                    recorder.update()
                }
                .onReceive(Timer.publish(every: 1, on: .main, in: .common).autoconnect()) { _ in recorder.update() }
            }
        }
    }
}
