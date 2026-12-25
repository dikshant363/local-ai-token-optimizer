import AppKit
import SwiftUI
import UniformTypeIdentifiers

struct ContextView: View {
    let viewModel: AppViewModel
    @State private var isDropTargeted = false

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack {
                Text("Repository Context")
                    .font(.largeTitle.weight(.semibold))
                Spacer()
                Button("Add Repository…") {
                    chooseFolder()
                }
            }

            Text("Drop a local Git repository folder here to track it for incremental indexing. LATO respects .gitignore and excludes secrets, .env files, and private keys.")
                .font(.callout)
                .foregroundStyle(.secondary)

            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(
                    isDropTargeted ? Color.accentColor : Color.secondary.opacity(0.4),
                    style: StrokeStyle(lineWidth: 2, dash: [6])
                )
                .frame(height: 110)
                .overlay {
                    Label("Drag and drop a repository folder", systemImage: "folder.badge.plus")
                        .foregroundStyle(isDropTargeted ? Color.accentColor : Color.secondary)
                }
                .onDrop(of: [.fileURL], isTargeted: $isDropTargeted) { providers in
                    for provider in providers {
                        _ = provider.loadObject(ofClass: URL.self) { url, _ in
                            guard let url, url.hasDirectoryPath else { return }
                            Task { @MainActor in
                                viewModel.addRepository(url)
                            }
                        }
                    }
                    return true
                }

            if viewModel.trackedRepositories.isEmpty {
                ContentUnavailableView("No Repositories Added", systemImage: "folder")
            } else {
                List {
                    ForEach(viewModel.trackedRepositories, id: \.self) { url in
                        HStack {
                            Image(systemName: "folder.fill")
                                .foregroundStyle(Color.accentColor)
                            VStack(alignment: .leading) {
                                Text(url.lastPathComponent).font(.headline)
                                Text(url.path).font(.caption).foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("Remove", role: .destructive) {
                                viewModel.removeRepository(url)
                            }
                            .buttonStyle(.borderless)
                        }
                    }
                }
            }
        }
        .padding(24)
    }

    private func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = true
        if panel.runModal() == .OK {
            for url in panel.urls {
                viewModel.addRepository(url)
            }
        }
    }
}
