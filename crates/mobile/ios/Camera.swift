import AVFoundation
import Accelerate

private let queue = DispatchQueue(label: "dev.kade.camera")
private var active: KadeCamera?

@_cdecl("kade_camera")
public func kadeCamera(_ token: Int64, _ width: Int, _ height: Int) {
    queue.async {
        if token < 0 && active?.token != -token { return }
        active?.session.stopRunning()
        active = nil
        guard token > 0 else { return }
        let camera = KadeCamera(token: token, width: width, height: height)
        active = camera
        AVCaptureDevice.requestAccess(for: .video) { allowed in
            queue.async {
                guard active === camera else { return }
                if allowed { camera.start() } else { camera.fail() }
            }
        }
    }
}

private final class KadeCamera: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate {
    let token: Int64
    let session = AVCaptureSession()
    private let width: Int
    private let height: Int
    private var rotation: AVCaptureDevice.RotationCoordinator?
    private var nextDecode = 0.0
    private var alpha: [UInt8]
    private var preview: [UInt8]

    init(token: Int64, width: Int, height: Int) {
        self.token = token
        self.width = width
        self.height = height
        alpha = Array(repeating: 255, count: width * height)
        preview = Array(repeating: 0, count: width * height * 4)
    }

    func fail() {
        kade_frame(token, nil, 0)
    }

    func start() {
        let devices = AVCaptureDevice.DiscoverySession(
            deviceTypes: [.builtInTripleCamera, .builtInDualWideCamera, .builtInWideAngleCamera],
            mediaType: .video, position: .back)
        guard let device = devices.devices.first,
              let input = try? AVCaptureDeviceInput(device: device),
              session.canAddInput(input) else { return fail() }
        session.addInput(input)
        guard session.canSetSessionPreset(.hd1920x1080) else { return fail() }
        session.sessionPreset = .hd1920x1080
        let output = AVCaptureVideoDataOutput()
        output.automaticallyConfiguresOutputBufferDimensions = false
        output.deliversPreviewSizedOutputBuffers = false
        output.videoSettings = [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
        ]
        output.alwaysDiscardsLateVideoFrames = true
        output.setSampleBufferDelegate(self, queue: queue)
        guard session.canAddOutput(output) else { return fail() }
        session.addOutput(output)
        rotation = AVCaptureDevice.RotationCoordinator(device: device, previewLayer: nil)
        if let connection = output.connection(with: .video) {
            _ = updateRotation(connection)
        }
        configure(device)
        NotificationCenter.default.addObserver(self, selector: #selector(interrupted(_:)),
            name: AVCaptureSession.wasInterruptedNotification, object: session)
        session.startRunning()
        if !session.isRunning { fail() }
    }

    @objc private func interrupted(_ notification: Notification) { fail() }

    private func configure(_ device: AVCaptureDevice) {
        do { try device.lockForConfiguration() } catch { return }
        defer { device.unlockForConfiguration() }
        // Start wide and let the virtual camera switch lenses for close focus.
        if let wide = device.virtualDeviceSwitchOverVideoZoomFactors.first?.doubleValue,
           wide >= device.minAvailableVideoZoomFactor, wide <= device.maxAvailableVideoZoomFactor {
            device.videoZoomFactor = wide
        }
        if device.isFocusModeSupported(.continuousAutoFocus) { device.focusMode = .continuousAutoFocus }
        if device.isExposureModeSupported(.continuousAutoExposure) { device.exposureMode = .continuousAutoExposure }
        if device.activeFormat.videoSupportedFrameRateRanges.contains(where: {
            $0.minFrameRate <= 30 && $0.maxFrameRate >= 30
        }) {
            device.activeVideoMinFrameDuration = CMTime(value: 1, timescale: 30)
        }
    }

    private func updateRotation(_ connection: AVCaptureConnection) -> Bool {
        guard let angle = rotation?.videoRotationAngleForHorizonLevelCapture,
              angle != connection.videoRotationAngle,
              connection.isVideoRotationAngleSupported(angle) else { return false }
        connection.videoRotationAngle = angle
        return true
    }

    func captureOutput(_ output: AVCaptureOutput, didOutput sample: CMSampleBuffer,
                       from connection: AVCaptureConnection) {
        guard active === self, !updateRotation(connection),
              let image = sample.imageBuffer else { return }
        let sourceWidth = CVPixelBufferGetWidthOfPlane(image, 0)
        let sourceHeight = CVPixelBufferGetHeightOfPlane(image, 0)
        guard sourceWidth >= width, sourceHeight >= height,
              CVPixelBufferLockBaseAddress(image, .readOnly) == kCVReturnSuccess else { return fail() }
        defer { CVPixelBufferUnlockBaseAddress(image, .readOnly) }
        guard let plane = CVPixelBufferGetBaseAddressOfPlane(image, 0) else { return fail() }
        let stride = CVPixelBufferGetBytesPerRowOfPlane(image, 0)
        let offset = (sourceHeight - height) / 2 * stride + (sourceWidth - width) / 2
        let base = plane.advanced(by: offset)
        renderPreview(base, stride: stride)
        let now = sample.presentationTimeStamp.seconds
        if now >= nextDecode {
            nextDecode = now + 1.0 / 6
            kade_frame(token, base.assumingMemoryBound(to: UInt8.self), stride)
        }
    }

    private func renderPreview(_ base: UnsafeMutableRawPointer, stride: Int) {
        func buffer(_ data: UnsafeMutableRawPointer?, _ rowBytes: Int) -> vImage_Buffer {
            vImage_Buffer(data: data, height: UInt(height), width: UInt(width), rowBytes: rowBytes)
        }
        alpha.withUnsafeMutableBufferPointer { mask in
            preview.withUnsafeMutableBufferPointer { pixels in
                var gray = buffer(base, stride)
                var opaque = buffer(mask.baseAddress, width)
                var bgra = buffer(pixels.baseAddress, width * 4)
                if vImageConvert_Planar8toARGB8888(&gray, &gray, &gray, &opaque, &bgra, 0) == kvImageNoError {
                    kade_preview(token, pixels.baseAddress!, pixels.count)
                }
            }
        }
    }
}
