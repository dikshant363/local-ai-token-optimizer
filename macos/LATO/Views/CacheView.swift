import SwiftUI

struct CacheView: View {
    let viewModel: AppViewModel
    @State private var confirmPurge = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                Text("Cache Management")
                    .font(.largeTitle.weight(.semibold))

                HStack(spacing: 12) {
                    Button("Verify Consistency") {
                        Task { await viewModel.verifyConsistency() }
                    }
                    .disabled(!viewModel.isConnected)

                    Button("Evict Expired") {
                        Task { await viewModel.evictExpired() }
                    }
                    .disabled(!viewModel.isConnected)

                    Button("Garbage Collect Blobs") {
                        Task { await viewModel.runGC() }
                    }
                    .disabled(!viewModel.isConnected)

                    Spacer()

                    Button("Purge All Cache…", role: .destructive) {
                        confirmPurge = true
                    }
                    .disabled(!viewModel.isConnected)
                }

                if let v = viewModel.lastVerify {
                    GroupBox("Last Consistency Check") {
                        LabeledContent("Result", value: v.ok ? "PASS" : "FAIL")
                        LabeledContent("Entries Checked", value: "\(v.entriesChecked)")
                        LabeledContent("Missing Blobs", value: "\(v.missingBlobs.count)")
                        LabeledContent("Corrupted Blobs", value: "\(v.corruptedBlobs.count)")
                        LabeledContent("Refcount Mismatches", value: "\(v.refcountMismatches.count)")
                        LabeledContent("Orphan Files", value: "\(v.orphanFiles)")
                    }
                }

                if let cs = viewModel.status?.cacheStats {
                    GroupBox("Exact Cache Summary") {
                        LabeledContent("Entries", value: "\(cs.entryCount)")
                        LabeledContent("Distinct Blobs", value: "\(cs.blobCount)")
                        LabeledContent("Original Size", value: ByteCountFormatter.string(fromByteCount: Int64(cs.totalOriginalBytes), countStyle: .file))
                        LabeledContent("On-Disk Blob Size", value: ByteCountFormatter.string(fromByteCount: Int64(cs.diskBlobBytes), countStyle: .file))
                    }
                }
            }
            .padding(24)
            .confirmationDialog(
                "Purge all exact cache entries?",
                isPresented: $confirmPurge,
                titleVisibility: .visible
            ) {
                Button("Purge All", role: .destructive) {
                    Task { await viewModel.purgeAllCache() }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("This permanently deletes all locally cached responses and unreferenced blobs.")
            }
        }
    }
}
