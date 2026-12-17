import AVFoundation

/// One instance per AVAudioEngine tap. A callback finishing after a route
/// change must never submit its buffer to the next stream.
final class AudioTap: @unchecked Sendable {
    private let lock = NSLock()
    private var client: Capture?
    private var lastBuffer = ContinuousClock.now
    private let rate: Double
    private let channels: Int

    init(client: Capture, format: AVAudioFormat) {
        self.client = client
        rate = format.sampleRate
        channels = Int(format.channelCount)
    }

    func stalled(at now: ContinuousClock.Instant = .now) -> Bool {
        lock.withLock { client != nil && now - lastBuffer >= .seconds(3) }
    }

    func invalidate() {
        lock.withLock { client = nil }
    }

    func submit(_ buffer: AVAudioPCMBuffer) throws {
        let format = buffer.format
        guard format.sampleRate == rate, Int(format.channelCount) == channels,
              format.commonFormat == .pcmFormatFloat32, !format.isInterleaved,
              let floats = buffer.floatChannelData else {
            throw CocoaError(.fileReadCorruptFile)
        }
        let frames = Int(buffer.frameLength)
        if frames == 0 { return }
        var pcm = Data(count: frames * channels * 2)
        pcm.withUnsafeMutableBytes { (bytes: UnsafeMutableRawBufferPointer) in
            for frame in 0..<frames {
                for ch in 0..<channels {
                    let sample = floats[ch][frame]
                    let clipped = max(-1, min(1, sample.isFinite ? sample : 0))
                    let value = Int16(clamping: Int(clipped * 32768)).littleEndian
                    bytes.storeBytes(of: value, toByteOffset: (frame * channels + ch) * 2, as: Int16.self)
                }
            }
        }
        try lock.withLock {
            guard let client else { return }
            try client.push(pcm: pcm)
            lastBuffer = .now
        }
    }
}
