import SwiftUI
import TapeDeckKit

/// Typed sign-in, as the Mac app's login screen (`player/ui/src/view/login.rs`): the wordmark, then a card with the
/// server address (checked with /api/health after typing stops; the answer is a chip inside the field), username,
/// password, Sign in and the recovery hint. Fields and the button are 48 pt and type at 16 pt, for a phone.
struct LoginView: View {
    @Environment(Session.self) private var session
    @State private var address = ""
    @State private var username = ""
    @State private var password = ""
    @State private var health = Health.idle
    /// Under the password: a wrong password or too many tries, nothing else.
    @State private var error: String?
    /// Fields left empty when Sign in was tapped. Each shows its line in its own slot until something is typed in it.
    @State private var empty: Set<Field> = []
    @State private var busy = false
    /// The camera is open on the Mac's "Pair a phone" code.
    @State private var scanning = false
    @FocusState private var focus: Field?
    /// The height of the wordmark and the card with no line under any field, and of the room the screen gives them
    /// with the keyboard down. The form's distance from the top comes from these two only, so an error line, the
    /// address warning or the keyboard never moves it.
    @State private var formH: CGFloat = 0
    @State private var roomH: CGFloat = 0

    private enum Field { case address, username, password }
    /// The space between a field and the line about it that is wrong.
    private static let errorTop = Th.captionGap
    /// The lower edge of the Sign in button: what must stay above the keyboard.
    private static let signInEdge = "sign-in-edge"
    /// What /api/health said about the typed address.
    private enum Health: Equatable { case idle, checking, ok(String), failed }

    var body: some View {
        ZStack {
            Th.window().ignoresSafeArea()
            GeometryReader { geo in
                ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        HStack(spacing: Th.brandGap) {
                            Glyph(icon: .vinyl, size: Th.iconLogo)
                            Text("tapedeck").style(Th.loginBrand)
                        }
                        .accessibilityElement(children: .combine)
                        // With the keyboard up the form scrolls up to show Sign in; the wordmark fades out rather
                        // than slide under the status bar. It keeps its space, so the card doesn't move.
                        .opacity(focus == nil ? 1 : 0)
                        .animation(.easeOut(duration: 0.2), value: focus == nil)
                        .accessibilityHidden(focus != nil)
                        .padding(.bottom, Th.loginBrandGap)
                        card
                    }
                    .frame(maxWidth: Th.loginW)
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { h in
                        if formH == 0 || plain { formH = h }
                    }
                    .padding(.horizontal, Th.pageInset390)
                    .padding(.top, top)
                    .padding(.bottom, Th.s16)
                    // Its own height, whatever the screen offers: a fixed offer makes the stack cut long lines short.
                    .fixedSize(horizontal: false, vertical: true)
                    // Pinned at a fixed distance from the top: an error line under a field adds height below it, and
                    // nothing above moves.
                    .frame(maxWidth: .infinity, minHeight: geo.size.height, alignment: .top)
                }
                // Nothing draws above the top safe area: what scrolls up fades out over the last 12 pt under the
                // status bar and is cut there.
                .mask {
                    VStack(spacing: 0) {
                        LinearGradient(colors: [.clear, .black], startPoint: .top, endPoint: .bottom).frame(height: Th.s12)
                        Color.black
                    }
                    .ignoresSafeArea(.container, edges: .bottom)
                    .ignoresSafeArea(.keyboard, edges: .bottom)
                }
                .scrollDismissesKeyboard(.interactively)
                .scrollBounceBehavior(.basedOnSize)
                // With the keyboard up the card is taller than the room above it. From the address down to Sign in
                // fits, so the button's lower edge goes to the top of the keyboard and the fields sit above it.
                .onChange(of: focus) { _, field in
                    guard let field else { return }
                    clearStale(field)
                    reveal(proxy)
                }
                .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidShowNotification)) { _ in reveal(proxy) }
                }
            }
            // The room with the keyboard down: this measure reaches under the keyboard, so it doesn't shrink when the
            // keyboard comes up.
            .background {
                Color.clear.ignoresSafeArea(.keyboard, edges: .bottom)
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { roomH = $0 }
            }
        }
        .onAppear {
            if address.isEmpty { address = session.lastAddress }
            #if DEBUG
            // `-TapedeckScan <link>`: open the scanner, which reads that link in place of the camera (PairScanner).
            if ProcessInfo.processInfo.arguments.contains("-TapedeckScan") { scanning = true }
            #endif
        }
        .fullScreenCover(isPresented: $scanning) { PairScanner().environment(session) }
    }

    /// The Mac centres the wordmark and card (`login.rs`: `center(Length::Fill)`). On a phone the empty form sits a
    /// little above centre: 40% of the room it leaves is above it and 60% below, which puts the card's middle near the
    /// screen's optical centre. It never comes closer to the top than the signed-in header's wordmark.
    private var top: CGFloat {
        guard formH > 0, roomH > formH else { return Th.loginTop390 }
        return max(Th.loginTop390, ((roomH - formH - Th.s16) * Self.above).rounded())
    }
    /// The share of the free room above the empty form.
    private static let above: CGFloat = 0.4

    /// The form as it first shows: no line under any field and no address warning. Only this height places the form.
    private var plain: Bool {
        empty.isEmpty && error == nil && health != .failed && (try? Client(address: address))?.sendsPasswordInClear != true
    }

    private var card: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("Connect to your server").style(Th.loginTitle).accessibilityAddTraits(.isHeader)
            Text("Tapedeck plays from the server you run at home.").style(Th.bodySm, Th.text3).padding(.top, Th.s6)

            label("Server address")
            box(.address) {
                HStack(spacing: Th.s8) {
                    TextField("", text: $address)
                        .font(Th.font(Th.monoInput))
                        .background(alignment: .leading) { placeholder("http://192.168.1.20:4540", shown: address.isEmpty, Th.monoInput) }
                        .keyboardType(.URL).textContentType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .submitLabel(.next)
                        .focused($focus, equals: .address)
                        .onSubmit { focus = .username }
                        .onChange(of: address) { empty.remove(.address); check() }
                        .accessibilityLabel("Server address")
                    switch health {
                    case .ok(let version):
                        Chip(icon: .check, label: version, ink: Th.accent, fill: Th.accent.opacity(Th.chipAlpha)).accessibilityIdentifier("login-health")
                    case .checking:
                        Chip(icon: nil, label: "Checking…", ink: Th.text2, fill: Th.fill2).accessibilityIdentifier("login-health")
                    case .idle, .failed: EmptyView()
                    }
                }
            }
            if empty.contains(.address) {
                fieldError("Enter the server address", "login-address-error")
            } else if health == .failed {
                fieldError("No tapedeck server at this address", "login-address-error")
            }
            if (try? Client(address: address))?.sendsPasswordInClear == true {
                Text("This address isn't encrypted and isn't on your home network. Your password would cross the internet in plain text. Use https or your Tailscale address.")
                    .style(Th.secondary, Th.warn).padding(.top, Th.s6).accessibilityIdentifier("login-clear-warning")
            }

            label("Username")
            box(.username) {
                TextField("", text: $username)
                    .font(Th.font(Th.input))
                    .background(alignment: .leading) { placeholder("owner", shown: username.isEmpty, Th.input) }
                    .textContentType(.username).textInputAutocapitalization(.never).autocorrectionDisabled()
                    .submitLabel(.next)
                    .focused($focus, equals: .username)
                    .onSubmit { focus = .password }
                    .onChange(of: username) { error = nil; empty.remove(.username) }
                    .accessibilityLabel("Username")
            }
            if empty.contains(.username) { fieldError("Enter your username", "login-username-error") }

            label("Password")
            box(.password) {
                SecureField("", text: $password)
                    .font(Th.font(Th.input))
                    .background(alignment: .leading) { placeholder("Password", shown: password.isEmpty, Th.input) }
                    .textContentType(.password)
                    .submitLabel(.go)
                    .focused($focus, equals: .password)
                    .onSubmit(submit)
                    .onChange(of: password) { error = nil; empty.remove(.password) }
                    .accessibilityLabel("Password")
            }
            if empty.contains(.password) {
                fieldError("Enter your password", "login-password-error")
            } else if let error {
                fieldError(error, "login-error")
            }

            Button(action: submit) {
                Text(busy ? "Signing in…" : "Sign in").style(Th.button, Th.inverse)
            }
            .buttonStyle(PrimaryButton())
            // Always tappable, as on the Mac: with a field empty, the tap says which one instead of signing in.
            .disabled(busy)
            .accessibilityIdentifier("login-submit")
            .padding(.top, Th.loginButtonGap)
            .padding(.bottom, Th.s12)
            .id(Self.signInEdge)

            // The Mac's System page: "Pair a phone", "Sign in on the phone app by scanning a code".
            Button { focus = nil; scanning = true } label: {
                Text("Scan a code").style(Th.button, Th.text)
            }
            .buttonStyle(PillButton())
            .frame(maxWidth: .infinity)
            .disabled(busy)
            .accessibilityIdentifier("login-scan")

            // The command has a line of its own, so it never breaks in the middle and is easy to read out or copy.
            Text("Forgot the password? On the server, run").style(Th.secondarySm, Th.text3).padding(.top, Th.loginHintGap - Th.s12)
            Text("tapedeck account password owner").style(Th.num, Th.text2).lineLimit(1).minimumScaleFactor(0.8)
                .textSelection(.enabled).padding(.top, Th.s8)
        }
        .padding(EdgeInsets(top: Th.loginPad, leading: Th.loginPad, bottom: Th.loginPadBottom, trailing: Th.loginPad))
        // The web player's phone panel (`.p-glass`): `solid-2` at 90% over a blur, a `line-2` border and its two
        // shadows, so the card stands off the window instead of sinking into it.
        .glass(RoundedRectangle(cornerRadius: Th.rPanel))
    }

    /// `label`: 12.5 / 500 `text-2`, 14 above and 6 below.
    private func label(_ s: String) -> some View {
        Text(s).style(Th.label, Th.text2).padding(.top, Th.labelTop).padding(.bottom, Th.labelGap).accessibilityHidden(true)
    }

    /// A field, as the Mac's `field_style`: `fill-1` and a `line-2` border that turns `text` while the field has the
    /// keyboard. Without the keyboard, the border is `danger` while the line under it says what is wrong. A tap
    /// anywhere in it types.
    private func box(_ field: Field, @ViewBuilder _ content: () -> some View) -> some View {
        let border = focus == field ? Th.text : wrong(field) ? Th.danger : Th.line2
        return content()
            .foregroundStyle(Th.text)
            .padding(.horizontal, Th.s12)
            .frame(minHeight: Th.field390)
            .background(Th.fill1, in: RoundedRectangle(cornerRadius: Th.rField))
            .overlay(RoundedRectangle(cornerRadius: Th.rField).strokeBorder(border, lineWidth: Th.lineW))
            .contentShape(Rectangle())
            .onTapGesture { focus = field }
    }

    /// A field that gets the keyboard drops its own line from the last Sign in tap ("Enter …", or the wrong password
    /// under the password), since it is being fixed. "No tapedeck server at this address" stays: it is still true
    /// until the address changes.
    private func clearStale(_ field: Field) {
        empty.remove(field)
        if field == .password { error = nil }
    }

    /// The field has a line under it saying what is wrong.
    private func wrong(_ field: Field) -> Bool {
        switch field {
        case .address: empty.contains(.address) || health == .failed
        case .username: empty.contains(.username)
        case .password: empty.contains(.password) || error != nil
        }
    }

    /// The line under a field that says what is wrong: `secondary` in `danger`, 10 pt under the field.
    private func fieldError(_ s: String, _ id: String) -> some View {
        Text(s).style(Th.secondary, Th.danger).padding(.top, Self.errorTop).accessibilityIdentifier(id)
    }

    /// A field's placeholder, the Mac's words in `text-3`, so it doesn't read as something typed. All three share
    /// this colour and the Regular cut; the address's is the mono Regular because its typed text is mono.
    private func placeholder(_ s: String, shown: Bool, _ t: Th.TypeStyle) -> some View {
        Text(s).style(t, Th.text3).lineLimit(1)
            .opacity(shown ? 1 : 0)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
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
        // A field left empty: say so under it and stay here.
        var missing: Set<Field> = []
        if address.trimmingCharacters(in: .whitespaces).isEmpty { missing.insert(.address) }
        if username.isEmpty { missing.insert(.username) }
        if password.isEmpty { missing.insert(.password) }
        guard missing.isEmpty else {
            empty = missing
            error = nil
            focus = nil
            return
        }
        busy = true
        error = nil
        // Put the keyboard away, so the answer under the password is on screen.
        focus = nil
        Task {
            do {
                try await session.signIn(address: address, username: username, password: password)
            } catch ClientError.unauthorized {
                error = "Wrong username or password"
            } catch ClientError.status(429) {
                error = "Too many tries. Wait 10 minutes."
            } catch {
                // Anything else means the address didn't answer as a tapedeck server; the line under the address says so.
                health = .failed
            }
            busy = false
        }
    }

    private func reveal(_ proxy: ScrollViewProxy) {
        withAnimation(.easeOut(duration: 0.2)) { proxy.scrollTo(Self.signInEdge, anchor: .bottom) }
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

/// The white full-width button (Sign in): `text` fill with an `inverse` label, radius 10, moves toward `base` while
/// pressed. Disabled, it is the same button at 40%: the label stays dark on the fill and is not dimmed a second time.
struct PrimaryButton: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .environment(\.isEnabled, true)
            .frame(maxWidth: .infinity, minHeight: Th.field390)
            .background(Th.text, in: RoundedRectangle(cornerRadius: Th.rField))
            .overlay(Th.base.opacity(configuration.isPressed ? Th.pressedMix : 0), in: RoundedRectangle(cornerRadius: Th.rField))
            .compositingGroup()
            .opacity(enabled ? 1 : Th.disabled)
    }
}
