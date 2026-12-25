import AppKit
import CoreMedia
import CoreVideo
import ScreenCaptureKit

private struct ObservationError: Error, CustomStringConvertible {
    let description: String
    init(_ description: String) { self.description = description }
}

private final class Observer: NSObject, SCStreamOutput, SCStreamDelegate, @unchecked Sendable {
    private var clock = mach_timebase_info_data_t()
    private let output: FileHandle
    private let columns: Range<Int>
    private let rows: Range<Int>

    init(_ path: String, columns: Range<Int>, rows: Range<Int>) throws {
        self.columns = columns
        self.rows = rows

        let url = URL(fileURLWithPath: path)
        try Data("display_ns,pts_ns,callback_ns,scene,green,width,height\n".utf8).write(to: url)
        output = try FileHandle(forWritingTo: url)
        try output.seekToEnd()
        mach_timebase_info(&clock)
    }

    private func nanos(_ ticks: UInt64) -> UInt64 {
        let factor = UInt64(clock.numer)
        let divisor = UInt64(clock.denom)
        return (ticks / divisor) * factor + (ticks % divisor) * factor / divisor
    }

    private func marker(_ base: UnsafePointer<UInt8>, _ width: Int, _ stride: Int) -> UInt32? {
        guard width >= 24 else { return nil }
        let top = 2 * stride + (width / 2 - 12) * 4
        var value: UInt32 = 0
        var check: UInt8 = 0
        for index in 0..<12 {
            let pixel = top + 8 * index
            let high = base[pixel + 1] >> 4
            let expected = index == 0 ? 0 : (index == 1 ? 255 : Int(high) * 16 + 8)
            for row in [pixel, pixel + stride] {
                for col in [row, row + 4] {
                    for channel in 0..<3 where abs(Int(base[col + channel]) - expected) > 4 {
                        return nil
                    }
                }
            }
            if (2..<10).contains(index) { value = (value << 4) | UInt32(high) }
            if index >= 10 { check = (check << 4) | high }
        }
        let expected = value ^ (value >> 8) ^ (value >> 16) ^ (value >> 24)
        return value != 0 && UInt8(truncatingIfNeeded: expected) == check ? value : nil
    }

    func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer,
                of outputType: SCStreamOutputType) {
        let callback = nanos(mach_absolute_time())
        guard outputType == .screen, sample.isValid,
              let metadata = CMSampleBufferGetSampleAttachmentsArray(
                sample, createIfNecessary: false
              ) as? [[SCStreamFrameInfo: Any]],
              let info = metadata.first,
              let raw = info[.status] as? Int, SCFrameStatus(rawValue: raw) == .complete,
              let buffer = sample.imageBuffer,
              CVPixelBufferGetPixelFormatType(buffer) == kCVPixelFormatType_32BGRA,
              CVPixelBufferLockBaseAddress(buffer, .readOnly) == kCVReturnSuccess else { return }
        defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }

        let width = CVPixelBufferGetWidth(buffer)
        let height = CVPixelBufferGetHeight(buffer)
        let stride = CVPixelBufferGetBytesPerRow(buffer)
        guard let data = CVPixelBufferGetBaseAddress(buffer)?.assumingMemoryBound(to: UInt8.self),
              height > 4, width * 4 <= stride,
              width >= columns.upperBound, height >= rows.upperBound else { return }

        let id = marker(data, width, stride) ?? 0
        var count = 0
        for y in rows {
            let row = data.advanced(by: y * stride)
            for x in columns {
                let offset = x * 4
                if row[offset + 1] > 167 && row[offset + 2] < 60 && row[offset] < 130 {
                    count += 1
                }
            }
        }

        let time = (info[.displayTime] as? UInt64).map(nanos) ?? 0
        let pts = CMTimeConvertScale(sample.presentationTimeStamp, timescale: 1_000_000_000, method: .default)
        let line = "\(time),\(pts.value),\(callback),\(id),\(count),\(width),\(height)\n"
        output.write(Data(line.utf8))
    }
}

@main
private struct Capture {
    static func main() async throws {
        _ = NSApplication.shared
        let arguments = CommandLine.arguments
        let region = arguments.dropFirst(3).compactMap { UInt16($0).map(Int.init) }
        guard arguments.count == 7, let pid = pid_t(arguments[1]), pid > 1,
              region.count == 4, region[2] > 0, region[3] > 0 else {
            throw ObservationError("Provide the test process ID, CSV path, x, y, width and height")
        }
        try await Task.sleep(for: .milliseconds(620))
        var target: SCWindow?
        for _ in 0..<75 {
            let content = try await SCShareableContent.excludingDesktopWindows(true, onScreenWindowsOnly: true)
            target = content.windows.first { window in
                window.windowLayer == 0 && window.owningApplication?.processID == pid
                    && window.frame.width >= 600 && window.frame.height >= 400
            }
            if target != nil { break }
            try await Task.sleep(for: .milliseconds(40))
        }
        guard let target else { throw ObservationError("No on-screen test window") }
        let filter = SCContentFilter(desktopIndependentWindow: target)
        let options = SCStreamConfiguration()
        options.width = Int(target.frame.width * CGFloat(filter.pointPixelScale))
        options.height = Int(target.frame.height * CGFloat(filter.pointPixelScale))
        options.minimumFrameInterval = CMTime(value: 1, timescale: 240)
        options.pixelFormat = kCVPixelFormatType_32BGRA
        options.colorSpaceName = CGColorSpace.sRGB
        options.showsCursor = false
        options.capturesAudio = false
        options.captureMicrophone = false
        options.ignoreShadowsSingleWindow = true

        let observer = try Observer(
            arguments[2],
            columns: region[0]..<(region[0] + region[2]),
            rows: region[1]..<(region[1] + region[3])
        )
        let stream = SCStream(filter: filter, configuration: options, delegate: observer)
        let queue = DispatchQueue(label: "dev.kade.measure.pixels")
        try stream.addStreamOutput(observer, type: .screen, sampleHandlerQueue: queue)
        try await stream.startCapture()
        while kill(pid, 0) == 0 {
            try await Task.sleep(for: .milliseconds(120))
        }
        try? await stream.stopCapture()
        queue.sync {}
    }
}
