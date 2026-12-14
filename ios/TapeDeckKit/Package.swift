// swift-tools-version:6.0
// TapeDeckKit: the iPhone app's server client and data types, with no UI.
// Its tests decode the same recorded server answers as the Mac app (player/core/tests/fixtures).
import PackageDescription

let package = Package(
    name: "TapeDeckKit",
    platforms: [.iOS(.v17), .macOS(.v14)],
    products: [.library(name: "TapeDeckKit", targets: ["TapeDeckKit"])],
    targets: [
        .target(name: "TapeDeckKit"),
        .testTarget(name: "TapeDeckKitTests", dependencies: ["TapeDeckKit"]),
    ],
    swiftLanguageModes: [.v5]
)
