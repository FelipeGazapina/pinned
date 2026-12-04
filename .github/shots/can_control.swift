// What this runner lets a shell do: Accessibility (window buttons and keys), screen capture and
// posting events. Given a screenshot path, it also checks that the image is not all one colour.

import ApplicationServices
import Cocoa

let checks: [(name: String, ok: Bool)] = [
    ("AXIsProcessTrusted", AXIsProcessTrusted()),
    ("CGPreflightScreenCaptureAccess", CGPreflightScreenCaptureAccess()),
    ("CGPreflightPostEventAccess", CGPreflightPostEventAccess()),
]
for check in checks {
    print("\(check.name) = \(check.ok)")
}
let denied = checks.filter { !$0.ok }.map { $0.name }
if !denied.isEmpty {
    print("DENIED: \(denied.joined(separator: ", "))")
    exit(1)
}

if CommandLine.arguments.count > 1 {
    let path = CommandLine.arguments[1]
    guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
          let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
        print("no image at \(path)")
        exit(1)
    }
    let width = image.width
    let height = image.height
    let bytesPerRow = width * 4
    let buffer = UnsafeMutableRawPointer.allocate(byteCount: bytesPerRow * height, alignment: 16)
    defer { buffer.deallocate() }
    guard let context = CGContext(data: buffer, width: width, height: height, bitsPerComponent: 8,
                                  bytesPerRow: bytesPerRow, space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else {
        print("cannot read the image at \(path)")
        exit(1)
    }
    context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
    var colours = Set<UInt32>()
    for y in stride(from: 0, to: height, by: 16) {
        for x in stride(from: 0, to: width, by: 16) {
            colours.insert(buffer.load(fromByteOffset: (y * width + x) * 4, as: UInt32.self))
        }
    }
    print("colours sampled in \(path): \(colours.count)")
    if colours.count < 2 {
        print("the screenshot is all one colour")
        exit(1)
    }
}
print("screen control and capture allowed")
