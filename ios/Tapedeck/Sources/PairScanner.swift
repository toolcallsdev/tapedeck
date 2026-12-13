import AVFoundation
import SwiftUI
import TapeDeckKit
import UIKit

/// Sign in by scanning the code the Mac shows under System, "Pair a phone". Full screen: the camera, the frame the code
/// goes in, and a glass card with the Mac's words and what went wrong. The code is read here and nowhere else; the app
/// doesn't register the tapedeck:// scheme, so no other app can pass it a link.
struct PairScanner: View {
    @Environment(Session.self) private var session
    @Environment(\.dismiss) private var dismiss
    @State private var reader = QRReader()
    @State private var camera = Camera.starting
    /// What was wrong with the last code read. Scanning goes on; the next good code replaces it.
    @State private var error: String?
    /// The server being signed in to, while it is. Codes read meanwhile are ignored.
    @State private var signingIn: String?
    /// The last code read. The camera sees the same code many times a second, and a wrong or expired code sent again
    /// would only use up the server's 8 tries: after a 401 or a 429 it is tried once while the scanner is open. After
    /// any other failure (no network yet, as while iOS asks for local network access) the same code can be tried again.
    @State private var tried: String?

    private enum Camera { case starting, live, denied, missing }

    var body: some View {
        ZStack {
            Th.window().ignoresSafeArea()
            if camera == .live {
                CameraPreview(capture: reader.capture).ignoresSafeArea().accessibilityHidden(true)
                RoundedRectangle(cornerRadius: Th.rHero).strokeBorder(Th.text, lineWidth: 2)
                    .frame(width: Th.qrBox, height: Th.qrBox)
                    .accessibilityHidden(true)
            }
            VStack(spacing: 0) {
                HStack {
                    Spacer()
                    Button { dismiss() } label: {
                        Glyph(icon: .close, size: Th.icon)
                            .frame(width: Th.minTap, height: Th.minTap)
                            .glass(Circle())
                    }
                    .accessibilityLabel("Close")
                    .accessibilityIdentifier("scan-close")
                }
                Spacer()
                card
            }
            .padding(.horizontal, Th.pageInset390)
            .padding(.bottom, Th.s16)
        }
        .task { await start() }
        .onDisappear { reader.stop() }
    }

    private var card: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Pair a phone").style(Th.loginTitle).accessibilityAddTraits(.isHeader)
            Text("Point your phone's camera at the code.").style(Th.bodySm, Th.text2).padding(.top, Th.s6)
            Text("On the Mac, open System and choose Pair a phone.").style(Th.bodySm, Th.text3).padding(.top, Th.s6)
            if let signingIn {
                Text("Signing in…").style(Th.button, Th.text).padding(.top, Th.s16).accessibilityIdentifier("scan-busy")
                Text(signingIn).style(Th.num, Th.text2).lineLimit(1).minimumScaleFactor(0.8).padding(.top, Th.s6)
            } else if let line = error ?? cameraLine {
                HStack(alignment: .firstTextBaseline, spacing: Th.s8) {
                    Glyph(icon: .warning, size: Th.iconSm, color: Th.danger)
                    Text(line).style(Th.secondary, Th.danger).fixedSize(horizontal: false, vertical: true)
                }
                .padding(.top, Th.s16)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("scan-error")
                if camera == .denied {
                    Button {
                        if let url = URL(string: UIApplication.openSettingsURLString) { UIApplication.shared.open(url) }
                    } label: {
                        Text("Open Settings").style(Th.button, Th.text)
                    }
                    .buttonStyle(PillButton())
                    .padding(.top, Th.s8)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(EdgeInsets(top: Th.loginPad, leading: Th.loginPad, bottom: Th.loginPadBottom, trailing: Th.loginPad))
        .glass(RoundedRectangle(cornerRadius: Th.rPanel))
    }

    private var cameraLine: String? {
        switch camera {
        case .denied: PairText.cameraDenied
        case .missing: PairText.noCamera
        case .starting, .live: nil
        }
    }

    private func start() async {
        #if DEBUG
        // The Simulator has no camera. `-TapedeckScan <link>` reads that link as if the camera had, for screenshots.
        let args = ProcessInfo.processInfo.arguments
        if let i = args.firstIndex(of: "-TapedeckScan"), args.indices.contains(i + 1) {
            read(args[i + 1])
            return
        }
        #endif
        guard AVCaptureDevice.default(for: .video) != nil else { camera = .missing; return }
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: break
        case .notDetermined:
            guard await AVCaptureDevice.requestAccess(for: .video) else { camera = .denied; return }
            // Closed while iOS asked: don't turn the camera on behind a scanner that is gone.
            guard !Task.isCancelled else { return }
        default:
            camera = .denied
            return
        }
        reader.onCode = { read($0) }
        guard reader.configure() else { camera = .missing; return }
        camera = .live
        reader.start()
    }

    /// Every QR code the camera reads comes here.
    private func read(_ text: String) {
        guard signingIn == nil, text != tried else { return }
        tried = text
        guard let link = PairLink(text) else {
            error = PairText.notACode
            return
        }
        error = nil
        signingIn = link.server
        Task {
            do {
                try await session.signIn(pairing: link)
                dismiss()
            } catch let e as ClientError {
                error = PairText.claimFailed(e, server: link.server)
                if e != .unauthorized && e != .status(429) { tried = nil }
            } catch {
                tried = nil
                self.error = PairText.claimFailed(.network(error.localizedDescription), server: link.server)
            }
            signingIn = nil
        }
    }
}

/// The camera, reading QR codes with AVFoundation's metadata output. `onCode` gets each code's text on the main thread.
final class QRReader: NSObject, AVCaptureMetadataOutputObjectsDelegate {
    let capture = AVCaptureSession()
    var onCode: (String) -> Void = { _ in }
    private let queue = DispatchQueue(label: "tapedeck.qr-camera")
    private var configured = false

    /// Connect the back camera to a QR reader. False when this phone has no camera the app can use.
    func configure() -> Bool {
        if configured { return true }
        guard let device = AVCaptureDevice.default(for: .video), let input = try? AVCaptureDeviceInput(device: device) else { return false }
        let output = AVCaptureMetadataOutput()
        capture.beginConfiguration()
        defer { capture.commitConfiguration() }
        guard capture.canAddInput(input), capture.canAddOutput(output) else { return false }
        capture.addInput(input)
        capture.addOutput(output)
        // The types an output offers are known only once it is in a session with a camera.
        guard output.availableMetadataObjectTypes.contains(.qr) else { return false }
        output.metadataObjectTypes = [.qr]
        output.setMetadataObjectsDelegate(self, queue: .main)
        configured = true
        return true
    }

    /// `startRunning` blocks until the camera is on, so it runs off the main thread.
    func start() {
        let capture = capture
        queue.async { if !capture.isRunning { capture.startRunning() } }
    }

    func stop() {
        let capture = capture
        queue.async { if capture.isRunning { capture.stopRunning() } }
    }

    func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
        for case let code as AVMetadataMachineReadableCodeObject in objects where code.type == .qr {
            if let text = code.stringValue { onCode(text) }
        }
    }
}

/// What the camera sees, filling its frame.
struct CameraPreview: UIViewRepresentable {
    let capture: AVCaptureSession

    final class Preview: UIView {
        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
        var preview: AVCaptureVideoPreviewLayer { layer as! AVCaptureVideoPreviewLayer }
    }

    func makeUIView(context: Context) -> Preview {
        let v = Preview()
        v.preview.session = capture
        v.preview.videoGravity = .resizeAspectFill
        return v
    }

    func updateUIView(_ v: Preview, context: Context) {}
}
