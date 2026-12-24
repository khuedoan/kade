import AVFoundation
import Foundation

final class Frames: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate {
    private var next = 0.0

    func captureOutput(_ output: AVCaptureOutput, didOutput sample: CMSampleBuffer,
                       from connection: AVCaptureConnection) {
        let now = sample.presentationTimeStamp.seconds
        guard now >= next, let image = sample.imageBuffer else { return }
        next = now + 1.0 / 6
        guard CVPixelBufferGetWidthOfPlane(image, 0) == 640,
              CVPixelBufferGetHeightOfPlane(image, 0) == 480,
              CVPixelBufferLockBaseAddress(image, .readOnly) == kCVReturnSuccess else { return }
        defer { CVPixelBufferUnlockBaseAddress(image, .readOnly) }
        guard let base = CVPixelBufferGetBaseAddressOfPlane(image, 0) else { return }
        let stride = CVPixelBufferGetBytesPerRowOfPlane(image, 0)
        var frame = Data(capacity: 640 * 480)
        for row in 0..<480 {
            frame.append(base.advanced(by: row * stride).assumingMemoryBound(to: UInt8.self), count: 640)
        }
        do { try FileHandle.standardOutput.write(contentsOf: frame) } catch { exit(1) }
    }
}

let frames = Frames()
let session = AVCaptureSession()
AVCaptureDevice.requestAccess(for: .video) { allowed in
    guard allowed, let camera = AVCaptureDevice.default(for: .video),
          let input = try? AVCaptureDeviceInput(device: camera),
          session.canAddInput(input) else { exit(1) }
    session.addInput(input)
    guard session.canSetSessionPreset(.vga640x480) else { exit(1) }
    session.sessionPreset = .vga640x480
    let output = AVCaptureVideoDataOutput()
    output.videoSettings = [
        kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
    ]
    output.alwaysDiscardsLateVideoFrames = true
    output.setSampleBufferDelegate(frames, queue: DispatchQueue(label: "dev.kade.camera"))
    guard session.canAddOutput(output) else { exit(1) }
    session.addOutput(output)
    session.startRunning()
}
dispatchMain()
