import SwiftUI
import TapeDeckKit

/// "Audiobooks and podcasts" on the System page, as in the web player's Settings: sign in to Audiobookshelf, or disconnect. Nothing shows
/// when this server has none to sign in to, or is older than this.
struct BooksSection: View {
    @Environment(Session.self) private var session
    @Environment(Player.self) private var player
    /// Goes up when the page reloads.
    let reload: Int
    let notify: (String) -> Void
    @State private var account: BookAccount?
    @State private var signing = false
    @State private var asksDisconnect = false
    @State private var busy = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let account, account.ready || account.canChoose {
                SettingsSection(title: "Audiobooks and podcasts", line: Self.line(account.state)) {
                    SettingsBox {
                        SettingsRow(symbol: "books.vertical.fill", title: "Audiobookshelf",
                                    line: account.state == .on ? account.username.map { "Signed in as \($0)" } : nil) {
                            if account.state == .on { SettingsStatus(text: "Connected", tone: .good) }
                            if account.state == .expired { SettingsStatus(text: "Signed out", tone: .bad) }
                        }
                        if account.state != .on {
                            SettingsRule(inset: DS.inset)
                            SettingsAction(title: account.state == .expired ? "Sign in" : "Connect") { signing = true }
                                .accessibilityIdentifier("books-connect")
                        }
                        if account.state != .off {
                            SettingsRule(inset: DS.inset)
                            SettingsAction(title: "Disconnect", kind: .destructive, busy: busy) { asksDisconnect = true }
                                .disabled(busy)
                                .accessibilityIdentifier("books-disconnect")
                        }
                    }
                }
            }
        }
        .task(id: reload) { await load() }
        .sheet(isPresented: $signing) {
            if let account { BookSignIn(account: account) { now($0, "Your audiobooks and podcasts are in Your Library") }.environment(session) }
        }
        .confirmationDialog("Disconnect Audiobookshelf?", isPresented: $asksDisconnect, titleVisibility: .visible) {
            Button("Disconnect", role: .destructive, action: disconnect)
        } message: {
            Text("Your books and your place in them stay in Audiobookshelf.")
        }
    }

    private static func line(_ state: BookState) -> String {
        switch state {
        case .on: "Everything there is in Your Library, and your place stays the same in every app."
        case .expired: "Audiobookshelf signed Tapedeck out. Sign in again to go on listening."
        case .off: "Play the audiobooks and podcasts on your own Audiobookshelf server here, from where its apps left off."
        }
    }

    private func load() async {
        guard session.demoFeed == nil, let client = session.client else { return }
        do {
            account = try await client.bookAccount()
        } catch ClientError.unauthorized {
            session.signedOut()
        } catch {}   // an older server, or an agent's sign-in: there is no such section. Else what was known stays
    }

    /// Another name, or none: the book that is open was the first one's.
    private func now(_ next: BookAccount, _ words: String) {
        if let account, next.isAnother(than: account) { player.leaveBooks() }
        account = next
        notify(words)
        Task { await BookStore.shared.load(session) }
    }

    private func disconnect() {
        guard !busy, let client = session.client else { return }
        busy = true
        Task {
            defer { busy = false }
            do {
                now(try await client.disconnectBooks(), "Disconnected from Audiobookshelf")
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                notify(errorWords(error))
            }
        }
    }
}

/// Name and password for Audiobookshelf, and its address for someone who may choose it. The password goes out with the request and is
/// kept nowhere.
private struct BookSignIn: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(Session.self) private var session
    let account: BookAccount
    let done: (BookAccount) -> Void
    @State private var url: String
    @State private var username: String
    @State private var password = ""
    @State private var wrong: String?
    @State private var busy = false
    private enum Field { case url, username, password }
    @FocusState private var focus: Field?

    init(account: BookAccount, done: @escaping (BookAccount) -> Void) {
        self.account = account
        self.done = done
        _url = State(initialValue: account.url ?? "")
        _username = State(initialValue: account.username ?? "")
    }

    private var ready: Bool {
        !username.trimmingCharacters(in: .whitespaces).isEmpty && !password.isEmpty
            && (!account.canChoose || !url.trimmingCharacters(in: .whitespaces).isEmpty)
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    Text("With your own Audiobookshelf username and password. Tapedeck uses the password once and does not keep it.")
                        .font(DS.rowSubtitle).foregroundStyle(DS.text2).fixedSize(horizontal: false, vertical: true)
                    if account.canChoose {
                        label("Address")
                        box(.url) {
                            TextField("", text: $url, prompt: prompt("http://192.168.1.20:13378"))
                                .keyboardType(.URL).textContentType(.URL).submitLabel(.next).onSubmit { focus = .username }
                                .accessibilityLabel("Address").accessibilityIdentifier("books-url")
                        }
                    }
                    label("Username")
                    box(.username) {
                        TextField("", text: $username, prompt: prompt("Username"))
                            .textContentType(.username).submitLabel(.next).onSubmit { focus = .password }
                            .accessibilityLabel("Username").accessibilityIdentifier("books-username")
                    }
                    label("Password")
                    box(.password) {
                        SecureField("", text: $password, prompt: prompt("Password"))
                            .textContentType(.password).submitLabel(.go).onSubmit(signIn)
                            .accessibilityLabel("Password").accessibilityIdentifier("books-password")
                    }
                    if let wrong {
                        Text(wrong).font(DS.caption).foregroundStyle(DS.danger).fixedSize(horizontal: false, vertical: true)
                            .padding(.top, 6).accessibilityIdentifier("books-error")
                    }
                    Button(busy ? "Signing in…" : "Sign in", action: signIn)
                        .buttonStyle(MintPill())
                        .disabled(busy || !ready)
                        .padding(.top, 28)
                        .accessibilityIdentifier("books-sign-in")
                }
                .padding(DS.inset)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(DS.elevated)
            .navigationTitle("Connect Audiobookshelf")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) { Button("Cancel") { dismiss() }.foregroundStyle(DS.text) }
            }
        }
        .presentationBackground(DS.elevated)
        .preferredColorScheme(.dark)
        .onAppear { focus = account.canChoose && url.isEmpty ? .url : username.isEmpty ? .username : .password }
    }

    private func prompt(_ s: String) -> Text { Text(s).foregroundStyle(DS.text3) }

    private func label(_ s: String) -> some View {
        Text(s).font(DS.font(14, .bold, relativeTo: .subheadline)).foregroundStyle(DS.text)
            .padding(.top, 20).padding(.bottom, 8).accessibilityHidden(true)
    }

    /// The sign-in page's field (`LoginView`).
    private func box(_ field: Field, @ViewBuilder _ content: () -> some View) -> some View {
        content()
            .font(DS.font(16))
            .foregroundStyle(DS.text)
            .textInputAutocapitalization(.never).autocorrectionDisabled()
            .focused($focus, equals: field)
            .padding(.horizontal, 16)
            .frame(minHeight: 52)
            .background(DS.card, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(focus == field ? DS.text : .clear, lineWidth: 1.5))
            .contentShape(Rectangle())
            .onTapGesture { focus = field }
    }

    private func signIn() {
        guard ready, !busy, let client = session.client else { return }
        busy = true
        wrong = nil
        let secret = password
        password = ""   // it leaves the form with the request
        Task {
            defer { busy = false }
            do {
                let next = try await client.connectBooks(url: account.canChoose ? url.trimmingCharacters(in: .whitespaces) : nil,
                                                         username: username.trimmingCharacters(in: .whitespaces), password: secret)
                guard session.client?.token == client.token else { return }
                dismiss()
                done(next)
            } catch ClientError.unauthorized {
                session.signedOut()
            } catch {
                wrong = errorWords(error)
                focus = .password
            }
        }
    }
}
