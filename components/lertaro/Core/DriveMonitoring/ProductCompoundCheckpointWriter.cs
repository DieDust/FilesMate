using System.Security.Cryptography;
using Lertaro.Core.IndexV2;
using Lertaro.Core.IndexV2.Delta;
using Lertaro.Core.IndexV2.Persistence;
using PublishedGeneration = Lertaro.Core.DriveMonitoring.ReadOnlySingleSourceOwner.PublishedGeneration;

namespace Lertaro.Core.DriveMonitoring;

internal sealed class ProductCompoundCheckpointWriter : IDisposable
{
    internal const string AuthorityName = "current.compound.source.json";
    internal const long SaveIntervalMs = 5 * 60 * 1000;
    internal sealed class SaveException(string operation, Exception cause) : IOException(operation, cause);
    internal readonly record struct Cut(Func<PublishedGeneration>? Publish, bool Merge = false);
    internal readonly record struct PeriodicCheck(long NowMs, long JournalFloor);

    readonly ProductDeltaOutput output;
    readonly string authority;
    CompoundSourceRecord selected;
    string? expectedAuthorityHash;
    FileStream? verifiedBase;
    long persistedRevision;
    long savedAt = Environment.TickCount64;
    bool unknown;

    internal Action<string>? FaultPoint { get; set; }

    internal ProductCompoundCheckpointWriter(ProductDeltaOutput output, CompoundSourceRecord verifiedSelected, string? expectedAuthorityHash = null)
    {
        this.output = output;
        selected = verifiedSelected;
        this.expectedAuthorityHash = expectedAuthorityHash;
        persistedRevision = expectedAuthorityHash != null ? 0 : -1;
        authority = Path.Combine(output.Root, AuthorityName);
    }

    long RequireCursor(CompactionStamp stamp)
    {
        if (unknown) throw new InvalidDataException("compound_reconciliation_required");
        if (stamp.JournalId != selected.Baseline.Journal || stamp.NextUsn is not long cursor || cursor < selected.AppliedCursor)
            throw new InvalidDataException("compound_stamp");
        return cursor;
    }

    internal bool ShouldSave(long revision, long cursor, PeriodicCheck? periodic)
    {
        if (revision == persistedRevision && cursor == selected.AppliedCursor) return false;
        if (periodic is not { } check || expectedAuthorityHash == null || selected.AppliedCursor <= check.JournalFloor)
            return true;
        return revision != persistedRevision && check.NowMs - savedAt >= SaveIntervalMs;
    }

    internal Cut Capture(LiveIndex live, CompactionStamp stamp, PeriodicCheck? periodic = null)
    {
        long cursor = RequireCursor(stamp);
        return live.Read((snapshot, delta) =>
        {
            selected.Baseline.CheckSnapshotHeader(snapshot);
            long revision = live.Revision;
            if (!ShouldSave(revision, cursor, periodic)) return default;
            // The new output must own its baseline before it becomes the selected authority.
            if (expectedAuthorityHash == null && selected.DeltaPath is { } deltaPath &&
                StringComparer.OrdinalIgnoreCase.Equals(selected.Baseline.SnapshotPath,
                    Path.Combine(Path.GetDirectoryName(deltaPath)!, selected.Baseline.Generation + ".idx")))
                return new Cut(null, Merge: true);
            var bytes = delta.TryEncodeCheckpoint(Convert.FromHexString(selected.Baseline.Hash), cursor);
            return bytes == null ? new Cut(null, Merge: true) : new Cut(() => CommitDelta(bytes, revision, cursor));
        });
    }

    PublishedGeneration CommitDelta(byte[] bytes, long revision, long cursor)
    {
        try
        {
            var basis = selected.Baseline;
            verifiedBase ??= VerifyBase(basis);
            using var receipt = output.Write(bytes);
            using var snapshot = Snapshot.Open(basis.SnapshotPath);
            var next = VerifyCandidate(basis, receipt, snapshot, cursor, selected with { Previous = null });
            return Publish(next, revision, checked(verifiedBase.Length + receipt.Length));
        }
        catch (Exception error) when (error is not SaveException)
        {
            throw new SaveException("checkpoint_delta_save", error);
        }
    }

    // The caller holds the mutation barrier. Preparing and verifying the new snapshot
    // leaves search available against the previous in-memory view.
    internal PublishedGeneration Compact(LiveIndex live, CompactionStamp stamp, Action<Action> finalize)
    {
        long cursor = RequireCursor(stamp);
        var counts = live.GetCounts();
        var path = output.Capability.Allocate();
        LiveIndex.StagedCompaction staged;
        try { staged = live.StageCompaction(path, stamp); }
        catch (Exception error) { throw new SaveException("checkpoint_snapshot_save", error); }
        using (staged)
        {
            FileStream? pin = ProductCommitNamespace.PinFile(path);
            try
            {
                ProductSnapshotWriteScope.RequirePublishedIdentity(output.Root, path, pin);
                var snapshot = staged.Candidate!;
                if (!snapshot.IsComplete || snapshot.NextUsn != cursor ||
                    snapshot.TotalFiles != counts.Files || snapshot.TotalDirs != counts.Dirs)
                    throw new InvalidDataException("checkpoint_readback");
                byte[] hash = SHA256.HashData(pin);
                var basis = selected.Baseline with
                {
                    Generation = Path.GetFileNameWithoutExtension(path),
                    SnapshotPath = path,
                    Hash = Convert.ToHexString(hash),
                    Cursor = cursor,
                };
                using var receipt = output.Write(new DeltaOverlay(snapshot).EncodeCheckpoint(hash, cursor));
                // A compacted baseline is complete. Retain a previous delta only when
                // it shares the active baseline, so a second full snapshot is temporary.
                var next = VerifyCandidate(basis, receipt, snapshot, cursor, previous: null);
                long totalBytes = checked(pin.Length + receipt.Length);
                PublishedGeneration? result = null;
                finalize(() =>
                {
                    if (!live.TryCommitCompaction(staged, _ => result = Publish(next, staged.Revision + 1, totalBytes)))
                        throw new InvalidDataException("checkpoint_barrier_changed");
                });
                verifiedBase?.Dispose();
                verifiedBase = pin;
                pin = null;
                return result ?? throw new InvalidOperationException("checkpoint_publication_not_executed");
            }
            catch (Exception error) when (error is not SaveException)
            {
                throw new SaveException("checkpoint_snapshot_validate", error);
            }
            finally { pin?.Dispose(); }
        }
    }

    static FileStream VerifyBase(ProductSourceRecord basis)
    {
        var pin = ProductCommitNamespace.PinFile(basis.SnapshotPath);
        try
        {
            if (!Convert.ToHexString(SHA256.HashData(pin)).Equals(basis.Hash, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("snapshot_hash");
            return pin;
        }
        catch { pin.Dispose(); throw; }
    }

    static CompoundSourceRecord VerifyCandidate(ProductSourceRecord basis, ProductDeltaOutput.Receipt receipt,
        Snapshot snapshot, long cursor, CompoundSourceRecord? previous)
    {
        basis.CheckSnapshotHeader(snapshot);
        if (!snapshot.IsComplete) throw new InvalidDataException("snapshot_incomplete");
        var restored = DeltaOverlay.LoadCheckpoint(snapshot, receipt.Path, Convert.FromHexString(basis.Hash));
        if (restored.NextUsn != cursor) throw new InvalidDataException("delta_cursor");
        return new(basis, receipt.Generation, receipt.Path, receipt.Sha256, cursor, previous);
    }

    PublishedGeneration Publish(CompoundSourceRecord next, long revision, long snapshotBytes)
    {
        try
        {
            byte[] record = next.Serialize();
            string nextHash = Convert.ToHexString(SHA256.HashData(record));
            var result = new PublishedGeneration(next.Baseline.SnapshotPath, next.DeltaPath, next.Baseline.Journal,
                next.AppliedCursor, authority, next.Generation, snapshotBytes);
            using var parents = new ProductCommitNamespace.Parents(output.Root);
            using var gate = ProductCommitNamespace.Gate(output.Root, true, CancellationToken.None);
            VerifyAuthority(next.AppliedCursor);
            WriteNew(next.DeltaPath! + ".source.json", record);
            string pending = Path.Combine(output.Root, next.Generation + ".compound.pending");
            WriteNew(pending, record);
            FaultPoint?.Invoke("before_commit");
            try
            {
                if (expectedAuthorityHash == null) File.Move(pending, authority, false);
                else File.Replace(pending, authority, null, true);
                FaultPoint?.Invoke("after_commit");
                Confirm(record);
            }
            catch (Exception error)
            {
                try { Confirm(record); }
                catch
                {
                    if (AuthorityUnchanged(next.AppliedCursor)) throw new SaveException("checkpoint_publish", error);
                    unknown = true;
                    throw new InvalidDataException("compound_commit_outcome_unknown", error);
                }
            }
            selected = next;
            persistedRevision = revision;
            savedAt = Environment.TickCount64;
            expectedAuthorityHash = nextHash;
            return result;
        }
        catch (Exception error) when (error is not SaveException)
        {
            throw new SaveException("checkpoint_publish", error);
        }
    }

    void VerifyAuthority(long cursor)
    {
        if (expectedAuthorityHash == null)
        {
            if (File.Exists(authority) || Directory.Exists(authority)) throw new InvalidDataException("compound_commit_conflict");
            return;
        }
        using var current = ProductCommitNamespace.PinFile(authority);
        if (current.Length > 32768 || Convert.ToHexString(SHA256.HashData(current)) != expectedAuthorityHash)
            throw new InvalidDataException("compound_commit_conflict");
        current.Position = 0;
        var committed = ProductSourceRecord.LoadCompatible(current);
        if (cursor < committed.AppliedCursor) throw new InvalidDataException("compound_commit_cursor_regressed");
    }

    bool AuthorityUnchanged(long cursor)
    {
        try { VerifyAuthority(cursor); return true; }
        catch { return false; }
    }

    static void WriteNew(string path, byte[] bytes)
    {
        using var file = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
        file.Write(bytes);
        file.Flush(true);
    }

    void Confirm(byte[] expected)
    {
        using var file = ProductCommitNamespace.PinFile(authority);
        if (file.Length != expected.Length) throw new InvalidDataException("compound_readback");
        var actual = new byte[expected.Length];
        file.ReadExactly(actual);
        if (!actual.AsSpan().SequenceEqual(expected)) throw new InvalidDataException("compound_readback");
    }

    internal ProductRetirementScheduler.Report Maintain(CancellationToken cancel)
    {
        if (unknown || expectedAuthorityHash == null) return new("not_published");
        int count = 0;
        output.Run(() =>
        {
            string root = output.Root;
            RecoverableGenerationRetirement.RequireOrdinary();
            ProductOutputPrivacy.Require(root);
            using var parents = new ProductCommitNamespace.Parents(root);
            using var gate = ProductCommitNamespace.Gate(root, false, cancel);
            ProductRetirementSafety.RequireKnown(root);
            VerifyAuthority(selected.AppliedCursor);
            var paths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            ProductIndexReclamation.Protect(selected, paths);
            // This writer only removes its own compound bases. A V1 authority
            // and its ownership ledger are independently maintained.
            if (!File.Exists(Path.Combine(root, ProductCommitNamespace.CommitName)) &&
                !File.Exists(Path.Combine(root, "ownership-ledger.json")))
                count += ProductSnapshotWriteScope.ReclaimUnreferenced(root, paths, cancel);
            using var pin = new ProductNamespace.Pins(root, true);
            var identity = ProductNamespace.Identity(pin.Leaf, true);
            count += ProductIndexReclamation.ReclaimDeltas(root, selected.Baseline.SourceId, identity, paths, cancel);
        });
        return new(count == 0 ? "idle" : "reclaimed", selected.Generation, count);
    }

    public void Dispose() => verifiedBase?.Dispose();
}
