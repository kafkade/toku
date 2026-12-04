import AVFoundation
import SwiftUI
import TokuKit

/// The iPhone camera scanner for ISBN barcodes. Only book barcodes (EAN-13 ISBNs) are accepted;
/// other barcodes are ignored and scanning continues. Without a camera, or without permission,
/// it offers typing the ISBN instead.
struct BarcodeScannerView: View {
    /// Called with each candidate code; returns true when the code was taken (scanning stops).
    let onCode: (String) -> Bool
    let onTypeISBN: () -> Void

    @State private var access = Access.current

    enum Access {
        case undetermined, granted, denied, unavailable, failed

        static var current: Access {
            guard AVCaptureDevice.default(for: .video) != nil else { return .unavailable }
            switch AVCaptureDevice.authorizationStatus(for: .video) {
            case .authorized: return .granted
            case .notDetermined: return .undetermined
            default: return .denied
            }
        }
    }

    var body: some View {
        switch access {
        case .granted:
            ZStack {
                CameraPreview(onCode: onCode, onFailure: { access = .failed })
                    .ignoresSafeArea(edges: .bottom)
                VStack {
                    Spacer()
                    RoundedRectangle(cornerRadius: 12)
                        .stroke(.white, lineWidth: 2)
                        .frame(width: 280, height: 110)
                    Text("Point the camera at the barcode on the back of the book")
                        .font(.callout)
                        .foregroundStyle(.white)
                        .multilineTextAlignment(.center)
                        .padding(8)
                        .background(.black.opacity(0.6), in: Capsule())
                        .padding(.top, 12)
                    Spacer()
                }
            }
            .accessibilityIdentifier("scan.camera")
        case .undetermined:
            ProgressView()
                .task {
                    _ = await AVCaptureDevice.requestAccess(for: .video)
                    access = .current
                }
        case .denied:
            fallback(
                "Camera Access Is Off",
                "To scan barcodes, allow camera access for toku in Settings. You can also type the ISBN.")
        case .unavailable:
            fallback("No Camera", "This device has no camera. Type the ISBN instead.")
        case .failed:
            fallback("Can't Use the Camera", "The camera couldn't start scanning. Type the ISBN instead.")
        }
    }

    private func fallback(_ title: String, _ message: String) -> some View {
        ContentUnavailableView {
            Label(title, systemImage: "camera")
        } description: {
            Text(message)
        } actions: {
            Button("Type the ISBN", action: onTypeISBN)
                .buttonStyle(.borderedProminent)
                .accessibilityIdentifier("scan.typeISBN")
        }
    }
}

/// Wraps the AVFoundation scanner.
private struct CameraPreview: UIViewControllerRepresentable {
    let onCode: (String) -> Bool
    let onFailure: () -> Void

    func makeUIViewController(context: Context) -> CameraScannerViewController {
        let controller = CameraScannerViewController()
        controller.onCode = onCode
        controller.onFailure = onFailure
        return controller
    }

    func updateUIViewController(_ controller: CameraScannerViewController, context: Context) {
        controller.onCode = onCode
        controller.onFailure = onFailure
    }
}

/// Runs the capture session (set up, started, and stopped on its own serial queue) and reports
/// EAN-13 codes until one is taken.
final class CameraScannerViewController: UIViewController, AVCaptureMetadataOutputObjectsDelegate {
    var onCode: ((String) -> Bool)?
    /// The camera couldn't be set up for barcodes.
    var onFailure: (() -> Void)?
    private let session = AVCaptureSession()
    private let sessionQueue = DispatchQueue(label: "dev.toku.scanner")
    private var previewLayer: AVCaptureVideoPreviewLayer?
    /// A code was taken: scanning is over for this scanner.
    private var accepted = false
    /// On screen: callbacks are only handled while visible.
    private var visible = false

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .black
        let layer = AVCaptureVideoPreviewLayer(session: session)
        layer.videoGravity = .resizeAspectFill
        view.layer.addSublayer(layer)
        previewLayer = layer
        sessionQueue.async { [session, weak self] in
            let output = AVCaptureMetadataOutput()
            guard let device = AVCaptureDevice.default(for: .video),
                let input = try? AVCaptureDeviceInput(device: device),
                session.canAddInput(input), session.canAddOutput(output)
            else {
                DispatchQueue.main.async { self?.onFailure?() }
                return
            }
            session.beginConfiguration()
            session.addInput(input)
            session.addOutput(output)
            guard output.availableMetadataObjectTypes.contains(.ean13) else {
                session.commitConfiguration()
                DispatchQueue.main.async { self?.onFailure?() }
                return
            }
            output.setMetadataObjectsDelegate(self, queue: .main)
            output.metadataObjectTypes = [.ean13]
            session.commitConfiguration()
            session.startRunning()
        }
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        visible = true
        // Back on screen (for example a cancelled dismissal): resume unless a code was taken.
        if !accepted {
            sessionQueue.async { [session] in
                if !session.isRunning && !session.inputs.isEmpty { session.startRunning() }
            }
        }
    }

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        previewLayer?.frame = view.bounds
    }

    override func viewWillDisappear(_ animated: Bool) {
        super.viewWillDisappear(animated)
        visible = false
        sessionQueue.async { [session] in session.stopRunning() }
    }

    func metadataOutput(
        _ output: AVCaptureMetadataOutput,
        didOutput metadataObjects: [AVMetadataObject],
        from connection: AVCaptureConnection
    ) {
        guard visible, !accepted else { return }
        let codes = metadataObjects.compactMap {
            ($0 as? AVMetadataMachineReadableCodeObject)?.stringValue
        }
        guard codes.contains(where: { onCode?($0) == true }) else { return }
        accepted = true
        UIImpactFeedbackGenerator(style: .medium).impactOccurred()
        sessionQueue.async { [session] in session.stopRunning() }
    }
}
