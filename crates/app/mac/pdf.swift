import CoreGraphics
import Foundation
import ImageIO

let args = CommandLine.arguments
guard args.count == 3 || args.count == 4,
      let path = args.last,
      let document = CGPDFDocument(URL(fileURLWithPath: path) as CFURL),
      document.isUnlocked,
      (1...Int(Int32.max)).contains(document.numberOfPages) else { exit(1) }

if args.count == 3 && args[1] == "count" {
    print("Pages: \(document.numberOfPages)")
    exit(0)
}

guard args.count == 4, args[1] == "page",
      let number = Int(args[2]), (1...document.numberOfPages).contains(number),
      let page = document.page(at: number) else { exit(1) }

// Core Graphics applies the page rotation. Size the bitmap for the rotated crop.
let box = page.getBoxRect(.cropBox).intersection(page.getBoxRect(.mediaBox))
guard !box.isEmpty, !box.isInfinite, box.width.isFinite, box.height.isFinite,
      page.rotationAngle.isMultiple(of: 90) else { exit(1) }
let swapped = !page.rotationAngle.isMultiple(of: 180)
let size = swapped ? CGSize(width: box.height, height: box.width) : box.size
let scale = 1600 / max(size.width, size.height)
guard scale.isFinite else { exit(1) }
let width = max(1, Int((size.width * scale).rounded()))
let height = max(1, Int((size.height * scale).rounded()))
let bounds = CGRect(x: 0, y: 0, width: width, height: height)
guard let colorSpace = CGColorSpace(name: CGColorSpace.sRGB),
      let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                              bytesPerRow: 0, space: colorSpace,
                              bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { exit(1) }
context.setFillColor(gray: 1, alpha: 1)
context.fill(bounds)
// getDrawingTransform positions the page but does not enlarge a small one.
context.scaleBy(x: scale, y: scale)
let pageBounds = CGRect(origin: .zero, size: size)
context.concatenate(page.getDrawingTransform(.cropBox, rect: pageBounds, rotate: 0,
                                             preserveAspectRatio: true))
context.clip(to: box)
context.drawPDFPage(page)

let data = NSMutableData()
guard let image = context.makeImage(),
      let output = CGImageDestinationCreateWithData(data, "public.png" as CFString, 1, nil)
else { exit(1) }
CGImageDestinationAddImage(output, image, nil)
guard CGImageDestinationFinalize(output) else { exit(1) }
FileHandle.standardOutput.write(data as Data)
