import SwiftUI
import TapeDeckKit

/// A Flow's recipe, as a settings sheet: its name, how much of each source, artists and tags, years, and two switches.
struct FlowEditor: View {
    let isNew: Bool
    /// Sends the recipe. The words of a refusal, which stay on the sheet; nil closes it.
    let save: (FlowRecipe) async -> String?
    @Environment(\.dismiss) private var dismiss
    @State private var draft: FlowRecipe
    @State private var artist = ""
    @State private var include = ""
    @State private var skip = ""
    @State private var saving = false
    @State private var failure: String?
    private let original: FlowRecipe

    init(recipe: FlowRecipe, isNew: Bool, save: @escaping (FlowRecipe) async -> String?) {
        self.isNew = isNew; self.save = save; original = recipe
        _draft = State(initialValue: recipe)
    }

    /// The draft with what is still typed in the fields.
    private var whole: FlowRecipe {
        var r = draft
        r.name = r.name.trimmingCharacters(in: .whitespacesAndNewlines)
        r.seedArtists = TokenField.adding(artist, to: r.seedArtists)
        r.includeTags = TokenField.adding(include, to: r.includeTags)
        r.skipTags = TokenField.adding(skip, to: r.skipTags)
        if let a = r.yearMin, let b = r.yearMax, a > b { r.yearMin = b; r.yearMax = a }
        return r
    }

    private var ready: Bool { !whole.name.isEmpty && draft.mix.total > 0 }

    var body: some View {
        NavigationStack {
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        if let failure { ProfileUI.Notice(message: failure).padding(.bottom, DS.inset) }
                        nameSection
                        mixSection
                        tokens.id("tokens")
                        yearsSection
                        switches
                    }
                    .padding(.horizontal, DS.inset)
                    .padding(.top, 12)
                    .padding(.bottom, 24)
                }
                .scrollDismissesKeyboard(.interactively)
                .task {
                    #if DEBUG
                    if DebugLaunch.value("-TapedeckAurral") == "flow-editor-more" {
                        try? await Task.sleep(for: .milliseconds(600))
                        proxy.scrollTo("tokens", anchor: .top)
                    }
                    #endif
                }
            }
            .background(DS.bg.ignoresSafeArea())
            .navigationTitle(isNew ? "New Flow" : "Edit recipe")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Cancel") { dismiss() }.tint(DS.text).accessibilityIdentifier("flow-editor-cancel")
                }
                ToolbarItem(placement: .topBarTrailing) {
                    if saving { ProgressView().controlSize(.small) } else {
                        Button(isNew ? "Create" : "Save") { send() }
                            .fontWeight(.semibold).tint(DS.accent).disabled(!ready)
                            .accessibilityIdentifier("flow-editor-save")
                    }
                }
            }
        }
        .disabled(saving)
        .interactiveDismissDisabled(saving || whole != original)
        .preferredColorScheme(.dark)
        .presentationDragIndicator(.visible)
        .presentationBackground(DS.bg)
    }

    private func send() {
        Haptic.light()
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        saving = true
        failure = nil
        Task {
            failure = await save(whole)
            saving = false
            if failure == nil { dismiss() }
        }
    }

    // MARK: sections

    private var nameSection: some View {
        SettingsSection(title: "Name") {
            SettingsBox {
                TextField("", text: $draft.name, prompt: Text("Flow name").foregroundStyle(DS.text2))
                    .font(DS.font(17, .regular, relativeTo: .body)).foregroundStyle(DS.text)
                    .submitLabel(.done)
                    .padding(.horizontal, DS.inset).frame(minHeight: SettingsMetrics.row)
                    .accessibilityLabel("Flow name")
                    .accessibilityIdentifier("flow-name")
            }
        }
    }

    private var mixSection: some View {
        SettingsSection(title: "Where songs come from",
                        line: draft.mix.total > 0 ? "The shares always add up to 100%." : "Turn up at least one source.") {
            SettingsBox {
                ForEach(Array(FlowText.sources.enumerated()), id: \.offset) { k, source in
                    if k > 0 { SettingsRule(inset: DS.inset) }
                    share(source.key, source.name, source.line)
                }
            }
        }
    }

    private func share(_ key: WritableKeyPath<FlowMixWeights, Double>, _ name: String, _ line: String) -> some View {
        let percent = draft.mix.percent(key)
        return VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline) {
                Text(name).font(DS.font(17, .regular, relativeTo: .body)).foregroundStyle(DS.text)
                Spacer(minLength: 8)
                Text("\(percent)%").font(DS.font(15, .medium, relativeTo: .subheadline)).monospacedDigit()
                    .foregroundStyle(percent > 0 ? DS.accent : DS.text2)
            }
            Text(line).font(DS.caption).foregroundStyle(DS.text2)
            Slider(value: Binding(get: { min(max(draft.mix[keyPath: key], 0), 100) }, set: { draft.mix[keyPath: key] = $0 }), in: 0...100, step: 5)
                .tint(DS.accent)
                .accessibilityLabel(name)
                .accessibilityValue("\(percent) percent of the mix")
        }
        .padding(.horizontal, DS.inset)
        .padding(.top, 12).padding(.bottom, 8)
    }

    @ViewBuilder private var tokens: some View {
        let unused = draft.mix.percent(\.artistsTags) == 0
        SettingsSection(title: "Artists to start from",
                        line: unused && !whole.seedArtists.isEmpty ? "Turn up Artists and tags above, or these artists aren't used."
                            : "Without any, the Flow follows who you played lately.") {
            SettingsBox { TokenField(prompt: "Add an artist", tokens: $draft.seedArtists, text: $artist, id: "flow-artists") }
        }
        SettingsSection(title: "Tags to include", line: "A genre or a mood, such as synth-pop or late night.") {
            SettingsBox { TokenField(prompt: "Add a tag", tokens: $draft.includeTags, text: $include, id: "flow-include") }
        }
        SettingsSection(title: "Tags to skip", line: "Also skips songs with the word in their title, such as live or remix.") {
            SettingsBox { TokenField(prompt: "Add a tag to skip", tokens: $draft.skipTags, text: $skip, id: "flow-skip") }
        }
    }

    private var yearsSection: some View {
        SettingsSection(title: "Years", line: draft.yearMin == nil && draft.yearMax == nil ? nil : "Songs without a known year are left out.") {
            SettingsBox {
                year("From", $draft.yearMin, "flow-year-from")
                SettingsRule(inset: DS.inset)
                year("To", $draft.yearMax, "flow-year-to")
            }
        }
    }

    private func year(_ label: String, _ value: Binding<Int?>, _ id: String) -> some View {
        let now = Calendar.current.component(.year, from: Date())
        // A year set on another device can lie outside the list: it is offered too.
        let years = Array(Set(Array(1950...now) + [value.wrappedValue].compactMap { $0 })).sorted(by: >)
        return HStack {
            Text(label).font(DS.font(17, .regular, relativeTo: .body)).foregroundStyle(DS.text)
            Spacer()
            Picker(label, selection: value) {
                Text("Any").tag(Int?.none)
                ForEach(years, id: \.self) { Text(String($0)).tag(Int?.some($0)) }
            }
            .pickerStyle(.menu).tint(DS.text2)
            .accessibilityIdentifier(id)
        }
        .padding(.leading, DS.inset).padding(.trailing, 4)
        .frame(minHeight: SettingsMetrics.row)
    }

    private var switches: some View {
        SettingsSection(title: "More") {
            SettingsBox {
                SettingsRow(symbol: "square.3.layers.3d.down.right", title: "Deeper cuts", line: "Past an artist's ten biggest songs.") {
                    Toggle("Deeper cuts", isOn: $draft.deeperCuts).labelsHidden().tint(DS.accent).accessibilityIdentifier("flow-deeper")
                }
                SettingsRule()
                SettingsRow(symbol: "waveform.slash", title: "Exclude from taste", line: "Playing this Flow doesn't shape your recommendations.") {
                    Toggle("Exclude from taste", isOn: $draft.excludeFromTaste).labelsHidden().tint(DS.accent).accessibilityIdentifier("flow-exclude")
                }
            }
        }
    }
}

/// Words as chips with an x, and a field that adds one on Return or a comma.
struct TokenField: View {
    let prompt: String
    @Binding var tokens: [String]
    @Binding var text: String
    let id: String
    @FocusState private var focused: Bool

    /// `typed` split at commas and added, without blanks or repeats.
    static func adding(_ typed: String, to tokens: [String]) -> [String] {
        typed.split(separator: ",").map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.reduce(into: tokens) { list, word in
            guard !word.isEmpty, !list.contains(where: { $0.caseInsensitiveCompare(word) == .orderedSame }) else { return }
            list.append(word)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if !tokens.isEmpty {
                WrapRow(spacing: 8) {
                    ForEach(tokens, id: \.self) { token in
                        Button { Haptic.selection(); withAnimation(.snappy(duration: 0.2)) { tokens.removeAll { $0 == token } } } label: {
                            HStack(spacing: 6) {
                                Text(token).font(DS.chipLabel).foregroundStyle(DS.text).lineLimit(1)
                                Image(systemName: "xmark").font(.system(size: 11, weight: .bold)).foregroundStyle(DS.text2)
                            }
                            .padding(.horizontal, 12).frame(height: DS.chipH)
                            .background(Color.white.opacity(0.14), in: Capsule())
                            .contentShape(Rectangle().inset(by: -4))
                        }
                        .buttonStyle(PressScale())
                        .accessibilityLabel("Remove \(token)")
                    }
                }
                .padding(.horizontal, DS.inset).padding(.top, 12)
            }
            TextField("", text: $text, prompt: Text(prompt).foregroundStyle(DS.text2))
                .font(DS.font(17, .regular, relativeTo: .body)).foregroundStyle(DS.text)
                .autocorrectionDisabled().submitLabel(.done)
                .focused($focused)
                .onSubmit {
                    let more = !text.isEmpty
                    add()
                    if more { focused = true }   // the next one can be typed right away
                }
                .onChange(of: text) { _, now in if now.contains(",") { add() } }
                .padding(.horizontal, DS.inset).frame(minHeight: SettingsMetrics.row)
                .accessibilityLabel(prompt)
                .accessibilityIdentifier(id)
        }
    }

    private func add() {
        withAnimation(.snappy(duration: 0.2)) { tokens = Self.adding(text, to: tokens) }
        text = ""
    }
}

/// Lays its views out left to right and wraps them into rows.
struct WrapRow: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let placed = place(subviews, width: proposal.width ?? .infinity)
        return CGSize(width: proposal.width ?? placed.width, height: placed.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (view, spot) in zip(subviews, place(subviews, width: bounds.width).spots) {
            view.place(at: CGPoint(x: bounds.minX + spot.minX, y: bounds.minY + spot.minY), proposal: ProposedViewSize(spot.size))
        }
    }

    private func place(_ views: Subviews, width: CGFloat) -> (spots: [CGRect], width: CGFloat, height: CGFloat) {
        var spots: [CGRect] = [], x: CGFloat = 0, y: CGFloat = 0, row: CGFloat = 0, widest: CGFloat = 0
        for view in views {
            var size = view.sizeThatFits(.unspecified)
            size.width = min(size.width, width)
            if x > 0, x + size.width > width { x = 0; y += row + spacing; row = 0 }
            spots.append(CGRect(origin: CGPoint(x: x, y: y), size: size))
            x += size.width + spacing
            row = max(row, size.height)
            widest = max(widest, x - spacing)
        }
        return (spots, widest, y + row)
    }
}
