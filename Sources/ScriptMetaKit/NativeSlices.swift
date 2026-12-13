import Foundation
import ScriptMetaKitFFI

// Slices borrow the enclosing FFI result. Decode them synchronously before
// the owner is released and return only Swift values from the decoder.
nonisolated func buffer<T>(ptr: UnsafePointer<T>?, len: Int) -> UnsafeBufferPointer<T> {
    guard let ptr, len > 0 else {
        return UnsafeBufferPointer(start: nil, count: 0)
    }
    return UnsafeBufferPointer(start: ptr, count: len)
}

nonisolated func buffer(from slice: SmkRootSnapshotSlice) -> UnsafeBufferPointer<SmkRootSnapshot> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkRootSnapshotRevisionSlice) -> UnsafeBufferPointer<SmkRootSnapshotRevision> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkRegisteredRootSignatureSlice) -> UnsafeBufferPointer<SmkRegisteredRootSignature> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkFileListSnapshotSlice) -> UnsafeBufferPointer<SmkFileListSnapshot> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkFileListSnapshotDetailsSlice) -> UnsafeBufferPointer<SmkFileListSnapshotDetails> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkFileListDirectoryStateRangeSlice) -> UnsafeBufferPointer<SmkFileListDirectoryStateRange> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkDirectoryStateEntrySlice) -> UnsafeBufferPointer<SmkDirectoryStateEntry> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkFileEntrySlice) -> UnsafeBufferPointer<SmkFileEntry> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkScriptItemSlice) -> UnsafeBufferPointer<SmkScriptItem> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkScriptIdDuplicateSlice) -> UnsafeBufferPointer<SmkScriptIdDuplicate> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkCandidateRecordSlice) -> UnsafeBufferPointer<SmkCandidateRecord> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkUpdateStatusEntrySlice) -> UnsafeBufferPointer<SmkUpdateStatusEntry> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkDistributionResolutionEntrySlice) -> UnsafeBufferPointer<SmkDistributionResolutionEntry> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkUpdateFailureEntrySlice) -> UnsafeBufferPointer<SmkUpdateFailureEntry> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkUpdateErrorEntrySlice) -> UnsafeBufferPointer<SmkUpdateErrorEntry> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkUtf8SliceSlice) -> UnsafeBufferPointer<SmkUtf8Slice> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkFileEntryChangeSlice) -> UnsafeBufferPointer<SmkFileEntryChange> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkFileIssueSlice) -> UnsafeBufferPointer<SmkFileIssue> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkWatchPathEventSlice) -> UnsafeBufferPointer<SmkWatchPathEvent> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkIgnoredWatchPathSlice) -> UnsafeBufferPointer<SmkIgnoredWatchPath> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkWatchRenameCandidateSlice) -> UnsafeBufferPointer<SmkWatchRenameCandidate> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkWatchRescanTargetSlice) -> UnsafeBufferPointer<SmkWatchRescanTarget> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func buffer(from slice: SmkScriptMetaBackupGenerationSlice) -> UnsafeBufferPointer<SmkScriptMetaBackupGeneration> {
    buffer(ptr: slice.ptr, len: slice.len)
}

nonisolated func updateProgress(from progress: SmkUpdateProgress) -> UpdateCheckProgress {
    UpdateCheckProgress(
        completedItems: progress.completed_items,
        totalItems: progress.total_items,
        itemID: optionalString(progress.item_id),
        scriptID: optionalString(progress.script_id),
        phase: string(progress.phase),
        message: string(progress.message)
    )
}

nonisolated func check(_ status: SmkStatus) throws {
    guard status == smkStatusOK else {
        throw ScriptMetaKitError.operationFailed(status, "SCRIPTMETAKit FFI status=\(status.rawValue)")
    }
}

nonisolated func optionalString(_ slice: SmkUtf8Slice) -> String? {
    let value = string(slice)
    return value.isEmpty ? nil : value
}

nonisolated func string(_ slice: SmkUtf8Slice) -> String {
    guard let ptr = slice.ptr, slice.len > 0 else { return "" }
    let buffer = UnsafeBufferPointer(start: ptr, count: slice.len)
    return String(decoding: buffer, as: UTF8.self)
}
