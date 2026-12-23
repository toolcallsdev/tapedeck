import SwiftUI
import TapeDeckKit

/// Sign in, in Spotify's sign-in layout: a dark page, our mark, a big bold "Sign in to Tapedeck", labelled 52 pt fields,
/// one full-width mint "Sign in" pill and quiet links under it ("Scan a code", "Need help?"). The server address is
/// checked with /api/health after typing stops; the answer is a small note inside the field. Setup help (including the
/// server command) is behind "Need help?".
struct LoginView: View {
    @Environment(Session.self) private var session
    @Environment(\.scenePhase) private var phase
    @State private var address = ""
    @State private var username = ""
    @State private var password = ""
    @State private var health = Health.idle
    /// Asking the typed address. The next check stops it, so an old answer never replaces a newer one.
    @State private var asking: Task<Void, Never>?
    /// Under the password: a wrong password or too many tries, nothing else.
    @State private var error: String?
    /// Fields left empty when Sign in was tapped. Each shows its line in its own slot until something is typed in it.
    @State private var empty: Set<Field> = []
    @State private var busy = false
    /// The camera is open on the Mac's "Pair a phone" code.
    @State private var scanning = false
    @State private var help = false
    @FocusState private var focus: Field?

    private enum Field { case address, username, password }
    /// The lower edge of the Sign in button: what must stay above the keyboard.
    private static let signInEdge = "sign-in-edge"
    /// What /api/health said about the typed address. `clear`: whether signing in there sends the password in plain text.
    private enum Health: Equatable { case idle, checking, ok(clear: Bool), failed }

    var body: some View {
        ZStack {
            DS.bg.ignoresSafeArea()
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(spacing: 0) {
                        AccountMark(size: 64).padding(.top, 40)
                        Text("Sign in to Tapedeck")
                            .font(DS.font(32, .heavy, relativeTo: .largeTitle)).foregroundStyle(DS.text)
                            .multilineTextAlignment(.center)
                            .padding(.top, 24)
                            .accessibilityAddTraits(.isHeader)
                        Text("Use the address and account of the server you run at home.")
                            .font(DS.rowSubtitle).foregroundStyle(DS.text2)
                            .multilineTextAlignment(.center)
                            .padding(.top, 8).padding(.horizontal, 16)
                        form.padding(.top, 32)
                    }
                    .frame(maxWidth: 420)
                    .padding(.horizontal, 24)
                    .padding(.bottom, 24)
                    .frame(maxWidth: .infinity)
                }
                .scrollDismissesKeyboard(.interactively)
                .scrollBounceBehavior(.basedOnSize)
                .onChange(of: focus) { _, field in
                    guard let field else { return }
                    clearStale(field)
                    reveal(proxy)
                }
                .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardDidShowNotification)) { _ in reveal(proxy) }
            }
        }
        .preferredColorScheme(.dark)
        .onAppear {
            if address.isEmpty { address = session.lastAddress }
            #if DEBUG
            // `-TapedeckScan <link>`: open the scanner, which reads that link in place of the camera (PairScanner).
            if ProcessInfo.processInfo.arguments.contains("-TapedeckScan") { scanning = true }
            #endif
        }
        // The first request to a home address makes iOS ask about the local network, and that request may fail before the
        // answer. The app is active again after the answer, and after a visit to the Settings app: ask the server again.
        .onChange(of: phase) { _, now in
            if now == .active, health == .checking || health == .failed { check() }
        }
        .fullScreenCover(isPresented: $scanning) { PairScanner().environment(session) }
        .sheet(isPresented: $help) { LoginHelp() }
    }

    private var form: some View {
        VStack(alignment: .leading, spacing: 0) {
            label("Server address")
            box(.address) {
                HStack(spacing: 8) {
                    TextField("", text: $address)
                        .font(DS.font(16))
                        .background(alignment: .leading) { placeholder("192.168.1.20:4540", shown: address.isEmpty) }
                        .keyboardType(.URL).textContentType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                        .submitLabel(.next)
                        .focused($focus, equals: .address)
                        .onSubmit { focus = .username }
                        .onChange(of: address) { empty.remove(.address); check() }
                        .accessibilityLabel("Server address")
                    switch health {
                    case .ok:
                        Image(systemName: "checkmark.circle.fill").foregroundStyle(DS.accent)
                            .accessibilityLabel("Server found").accessibilityIdentifier("login-health")
                    case .checking:
                        ProgressView().controlSize(.small).accessibilityLabel("Checking").accessibilityIdentifier("login-health")
                    case .idle, .failed: EmptyView()
                    }
                }
            }
            if empty.contains(.address) {
                fieldError("Enter the server address", "login-address-error")
            } else if health == .failed {
                fieldError(PairText.noAnswer("No Tapedeck server answers at this address", from: address), "login-address-error")
            }
            if sendsPasswordInClear {
                Text("This address isn't encrypted and isn't on your home network, so your password would cross the internet in plain text. Use an https address or your Tailscale address.")
                    .font(DS.caption).foregroundStyle(Th.warn).padding(.top, 6).accessibilityIdentifier("login-clear-warning")
            }

            label("Username")
            box(.username) {
                TextField("", text: $username)
                    .font(DS.font(16))
                    .background(alignment: .leading) { placeholder("Username", shown: username.isEmpty) }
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
                    .font(DS.font(16))
                    .background(alignment: .leading) { placeholder("Password", shown: password.isEmpty) }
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
                Text(busy ? "Signing in…" : "Sign in")
            }
            .buttonStyle(MintPill())
            // Always tappable, as on the Mac: with a field empty, the tap says which one instead of signing in.
            .disabled(busy)
            .accessibilityIdentifier("login-submit")
            .padding(.top, 28)
            .id(Self.signInEdge)

            // The Mac's Settings: "Add your phone", "Scan a code with the phone app to sign in".
            VStack(spacing: 0) {
                Button { focus = nil; scanning = true } label: {
                    Text("Scan a code instead").font(DS.link).foregroundStyle(DS.text)
                        .frame(maxWidth: .infinity, minHeight: DS.minTap).contentShape(Rectangle())
                }
                .buttonStyle(PressScale())
                .disabled(busy)
                .accessibilityIdentifier("login-scan")
                Button { focus = nil; help = true } label: {
                    Text("Need help?").font(DS.font(14, .regular, relativeTo: .subheadline)).foregroundStyle(DS.text2)
                        .frame(maxWidth: .infinity, minHeight: DS.minTap).contentShape(Rectangle())
                }
                .buttonStyle(PressScale())
                .accessibilityIdentifier("login-help")
            }
            .padding(.top, 8)
        }
    }

    /// A field's label: 14 bold white, 20 above and 8 below.
    private func label(_ s: String) -> some View {
        Text(s).font(DS.font(14, .bold, relativeTo: .subheadline)).foregroundStyle(DS.text)
            .padding(.top, 20).padding(.bottom, 8).accessibilityHidden(true)
    }

    /// A field: 52 pt on `#2A2A2A`, radius 8, a white border while it has the keyboard and a red one while the line
    /// under it says what is wrong. A tap anywhere in it types.
    private func box(_ field: Field, @ViewBuilder _ content: () -> some View) -> some View {
        let border = focus == field ? DS.text : wrong(field) ? DS.danger : Color.clear
        return content()
            .foregroundStyle(DS.text)
            .padding(.horizontal, 16)
            .frame(minHeight: 52)
            .background(DS.card, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(border, lineWidth: 1.5))
            .contentShape(Rectangle())
            .onTapGesture { focus = field }
    }

    /// A field that gets the keyboard drops its own line from the last Sign in tap ("Enter …", or the wrong password
    /// under the password), since it is being fixed. "No Tapedeck server" stays: it is still true until the next check.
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

    /// The line under a field that says what is wrong: 13 pt red, 6 under the field.
    private func fieldError(_ s: String, _ id: String) -> some View {
        Text(s).font(DS.caption).foregroundStyle(DS.danger).padding(.top, 6).accessibilityIdentifier(id)
    }

    /// A field's placeholder in grey, so it doesn't read as something typed.
    private func placeholder(_ s: String, shown: Bool) -> some View {
        Text(s).font(DS.font(16)).foregroundStyle(DS.text3).lineLimit(1)
            .opacity(shown ? 1 : 0)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }

    /// Going by the typed address, until the check says whether the server sends this phone on to https.
    private var sendsPasswordInClear: Bool {
        if case .ok(let clear) = health { return clear }
        return (try? Client(address: address))?.sendsPasswordInClear == true
    }

    private func check() {
        asking?.cancel()
        let a = address
        health = a.trimmingCharacters(in: .whitespaces).isEmpty ? .idle : .checking
        guard health == .checking else { return }
        asking = Task {
            try? await Task.sleep(for: .milliseconds(500))
            guard !Task.isCancelled else { return }
            let h = try? await (try? Client(address: a))?.health()
            guard !Task.isCancelled else { return }
            if let h, h.answer.name == "tapedeck" { health = .ok(clear: h.at.sendsPasswordInClear) } else { health = .failed }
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
            } catch ClientError.rejected(let words) {
                error = words   // the password was right, but this account can't sign in: the server says why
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


/// Setup help behind "Need help?": where the address comes from, and how to get a password back. The one place a
/// server command appears, as a block that can be selected and copied.
private struct LoginHelp: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    item("Where do I find the address?",
                         "It is the address of the computer that runs Tapedeck, followed by the port, for example 192.168.1.20:4540. The Mac app shows it in its Tapedeck menu, after Phones on this Wi-Fi. Your phone must be on the same Wi-Fi, or connected through Tailscale.")
                    item("Rather not type it?",
                         "In the Mac app, open Settings and choose Show a code next to Add your phone. Then tap Scan a code here and point the camera at it.")
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Forgot the password?").font(DS.font(17, .bold)).foregroundStyle(DS.text)
                        Text("On the server, set a new one with this command.").font(DS.rowSubtitle).foregroundStyle(DS.text2)
                        Text("tapedeck account password owner")
                            .font(.system(size: 14, design: .monospaced)).foregroundStyle(DS.text)
                            .textSelection(.enabled)
                            .padding(14).frame(maxWidth: .infinity, alignment: .leading)
                            .background(DS.card, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        Text("Or, in the Tapedeck app on that computer, open Manage server, Users and your name.")
                            .font(DS.rowSubtitle).foregroundStyle(DS.text2)
                    }
                }
                .padding(DS.inset)
            }
            .background(DS.elevated)
            .navigationTitle("Need help?")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { Button("Done") { dismiss() }.foregroundStyle(DS.text) }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationBackground(DS.elevated)
        .preferredColorScheme(.dark)
    }

    private func item(_ title: String, _ body: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title).font(DS.font(17, .bold)).foregroundStyle(DS.text)
            Text(body).font(DS.rowSubtitle).foregroundStyle(DS.text2).fixedSize(horizontal: false, vertical: true)
        }
    }
}
