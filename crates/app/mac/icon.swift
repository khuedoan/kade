import AppKit

let source = try String(contentsOfFile: CommandLine.arguments[1], encoding: .utf8)
    .replacingOccurrences(of: "currentColor", with: "#8edd91")
let folder = URL(fileURLWithPath: CommandLine.arguments[2], isDirectory: true)
guard let symbol = NSImage(data: Data(source.utf8)) else { throw CocoaError(.fileReadCorruptFile) }

for points in [16, 32, 128, 256, 512] {
    for scale in 1...2 {
        let size = points * scale
        guard let bitmap = NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8,
            samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0
        ), let graphics = NSGraphicsContext(bitmapImageRep: bitmap) else {
            throw CocoaError(.coderInvalidValue)
        }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = graphics
        let factor = CGFloat(size) / 1024
        graphics.cgContext.scaleBy(x: factor, y: factor)
        let tile = NSBezierPath(roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824),
                                xRadius: 185, yRadius: 185)
        let top = NSColor(srgbRed: 49/255, green: 51/255, blue: 53/255, alpha: 1)
        let base = NSColor(srgbRed: 26/255, green: 28/255, blue: 30/255, alpha: 1)
        NSGradient(starting: top, ending: base)?.draw(in: tile, angle: -90)
        let inset: CGFloat = points <= 32 ? 144 : 176
        symbol.draw(in: NSRect(x: 0, y: 0, width: 1024, height: 1024).insetBy(dx: inset, dy: inset))
        NSGraphicsContext.restoreGraphicsState()
        let suffix = scale == 2 ? "@2x" : ""
        guard let image = bitmap.representation(using: .png, properties: [:]) else {
            throw CocoaError(.fileWriteUnknown)
        }
        try image.write(to: folder.appendingPathComponent("icon_\(points)x\(points)\(suffix).png"))
    }
}
