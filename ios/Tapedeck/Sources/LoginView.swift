import SwiftUI
import TapeDeckKit

/// Typed sign-in, as the Mac app's login screen (`player/ui/src/view/login.rs`): the wordmark, then a card with the
/// server address (checked with /api/health after typing stops), username, password, Sign in and the recovery hint.
struct LoginView: View {
    @Environment(Session.self) private var session
    @State private var address = ""
    @State private var username = ""
    @State private var password = ""
    @State private var health = Health.idle
    @State private var error: String?
    @State private var busy = false
    @FocusState private var focus: Field?

    private enum Field { case address, username, password }
    /// What /api/health said about the typed address.
    private enum Health: Equatable { case idle, checking, ok(String), failed }

    var body: some View {
        ZStack {
            Th.window().ignoresSafeArea()
            GeometryReader { geo in
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        HStack(spacing: Th.brandGap) {
                            Glyph(icon: .vinyl, size: Th.iconLogo)
                            Text("tapedeck").style(Th.loginBrand)
                        }
                        .accessibilityElement(children: .combine)
                        .padding(.bottom, Th.loginBrandGap)
                        card
                    }
                    .frame(maxWidth: Th.loginW)
                    .padding(.horizontal, Th.pageInset390)
                    .padding(.vertical, Th.s16)
                    // Its own height, whatever the screen offers: a fixed offer makes the stack cut long lines short.
                    .fixedSize(horizontal: false, vertical: true)
                    // Centred, as on the Mac. With the keyboard up the space is shorter than the card, so the card
                    // starts at the top and the three fields stay above the keyboard.
                    .frame(maxWidth: .infinity, minHeight: geo.size.height)
                }
                .scrollDismissesKeyboard(.interactively)
                .scrollBounceBehavior(.basedOnSize)
            }
        }
        .onAppear { if address.isEmpty { address = session.lastAddress } }
    }

    private var card: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Connect to your server").style(Th.loginTitle).accessibilityAddTraits(.isHeader)
            Text("Tapedeck plays from the server you run at home.").style(Th.bodySm, Th.text3).padding(.top, Th.s6)

            label("Server address")
            box(.address) {
                HStack(spacing: Th.s8) {
                    TextField("", text: $address, prompt: Text("http://192.168.1.20:4540").foregroundStyle(Th.text3))
                        .font(Th.font(Th.monoField))
                        .keyboardType(.URL).textContentType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .submitLabel(.next)
                        .focused($focus, equals: .address)
                        .onSubmit { focus = .username }
                        .onChange(of: address) { check() }
                        .accessibilityLabel("Server address")
                    switch health {
                    case .ok(let version): Chip(icon: .check, label: version, ink: Th.accent, fill: Th.accent.opacity(Th.chipAlpha))
                    case .checking: Chip(icon: nil, label: "Checking…", ink: Th.text2, fill: Th.fill2)
                    case .idle, .failed: EmptyView()
                    }
                }
            }
            if health == .failed {
                Text("No tapedeck server at this address").style(Th.secondary, Th.danger).padding(.top, Th.s6)
            }
            if (try? Client(address: address))?.sendsPasswordInClear == true {
                Text("This address isn't encrypted and isn't on your home network. Your password would cross the internet in plain text. Use https or your Tailscale address.")
                    .style(Th.secondary, Th.warn).padding(.top, Th.s6).accessibilityIdentifier("login-clear-warning")
            }

            label("Username")
            box(.username) {
                TextField("", text: $username, prompt: Text("owner").foregroundStyle(Th.text3))
                    .font(Th.font(Th.body))
                    .textContentType(.username).textInputAutocapitalization(.never).autocorrectionDisabled()
                    .submitLabel(.next)
                    .focused($focus, equals: .username)
                    .onSubmit { focus = .password }
                    .accessibilityLabel("Username")
            }

            label("Password")
            box(.password) {
                SecureField("", text: $password, prompt: Text("Password").foregroundStyle(Th.text3))
                    .font(Th.font(Th.body))
                    .textContentType(.password)
                    .submitLabel(.go)
                    .focused($focus, equals: .password)
                    .onSubmit(submit)
                    .accessibilityLabel("Password")
            }
            if let error {
                Text(error).style(Th.secondary, Th.danger).padding(.top, Th.s6).accessibilityIdentifier("login-error")
            }

            Button(action: submit) {
                Text(busy ? "Signing in…" : "Sign in").style(Th.button, Th.inverse)
            }
            .buttonStyle(PrimaryButton())
            .disabled(busy || address.isEmpty || username.isEmpty || password.isEmpty)
            .padding(.top, Th.loginButtonGap)

            Text("Forgot the password? On the server, run \(Text("tapedeck account password owner").font(Th.font(Th.num)).foregroundStyle(Th.text2))")
                .style(Th.secondarySm, Th.text3).padding(.top, Th.loginHintGap)
        }
        .padding(EdgeInsets(top: Th.loginPad, leading: Th.loginPad, bottom: Th.loginPadBottom, trailing: Th.loginPad))
        .background(Th.panel, in: RoundedRectangle(cornerRadius: Th.rPanel))
        .overlay(RoundedRectangle(cornerRadius: Th.rPanel).strokeBorder(Th.line, lineWidth: Th.lineW))
    }

    /// `label`: 12.5 / 500 `text-2`, 14 above and 6 below.
    private func label(_ s: String) -> some View {
        Text(s).style(Th.label, Th.text2).padding(.top, Th.labelTop).padding(.bottom, Th.labelGap).accessibilityHidden(true)
    }

    /// A field: `fill-1`, a `line-2` border that turns `text` with the keyboard in it. A tap anywhere in it types.
    private func box(_ field: Field, @ViewBuilder _ content: () -> some View) -> some View {
        content()
            .foregroundStyle(Th.text)
            .padding(.horizontal, Th.s12)
            .frame(minHeight: Th.minTap)
            .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rField))
            .overlay(RoundedRectangle(cornerRadius: Th.rField).strokeBorder(focus == field ? Th.text : Th.line2, lineWidth: Th.lineW))
            .contentShape(Rectangle())
            .onTapGesture { focus = field }
    }

    private func check() {
        let a = address
        health = a.trimmingCharacters(in: .whitespaces).isEmpty ? .idle : .checking
        guard health == .checking else { return }
        Task {
            try? await Task.sleep(for: .milliseconds(500))
            guard a == address else { return }
            let h = try? await (try? Client(address: a))?.health()
            guard a == address else { return }
            if let h, h.name == "tapedeck" { health = .ok(h.version.map { "v\($0)" } ?? "tapedeck") } else { health = .failed }
        }
    }

    private func submit() {
        guard !busy else { return }
        busy = true
        error = nil
        // Put the keyboard away, so the answer under the password is on screen.
        focus = nil
        Task {
            do { try await session.signIn(address: address, username: username, password: password) }
            catch let e as ClientError { error = e.errorDescription }
            catch { self.error = error.localizedDescription }
            busy = false
        }
    }
}

/// 22 pt chip (`.chip`): a state colour on its 13% tint, or `text-2` on `fill-2`.
struct Chip: View {
    let icon: Icon?
    let label: String
    let ink: Color
    let fill: Color

    var body: some View {
        HStack(spacing: Th.chipGap) {
            if let icon { Glyph(icon: icon, size: Th.iconChip, color: ink) }
            Text(label).style(Th.labelSm, ink).lineLimit(1)
        }
        .padding(.horizontal, Th.s8)
        .frame(minHeight: Th.chipH)
        .background(fill, in: Capsule())
        .fixedSize()
    }
}

/// The white full-width button (Sign in): `text` fill, radius 10, moves toward `base` while pressed.
struct PrimaryButton: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .frame(maxWidth: .infinity, minHeight: Th.minTap)
            .background(Th.text, in: RoundedRectangle(cornerRadius: Th.rField))
            .overlay(Th.base.opacity(configuration.isPressed ? Th.pressedMix : 0), in: RoundedRectangle(cornerRadius: Th.rField))
            .opacity(enabled ? 1 : Th.disabled)
    }
}
