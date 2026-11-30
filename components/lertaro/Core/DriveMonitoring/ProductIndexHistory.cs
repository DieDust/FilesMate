using System.Text;

namespace Lertaro.Core.DriveMonitoring;

// Upgrade cleanup runs under the ordinary output capability after verifying the
// saved source. It traverses only the app's direct, private output children.
internal sealed class ProductIndexHistory(string activeOutput, ProductSelectedOutput? allocation, ProductAuthorizedSource source,
    CompoundSourceRecord? validatedReplacement = null)
{
    int nextDirectory;
    long sweepAfter;

    internal int Reclaim(CancellationToken cancel)
    {
        var container = Path.GetDirectoryName(activeOutput)!;
        if (allocation is { IsContainer: true } ? allocation.Parent != container : !ProductOutputPrivacy.IsLocal(activeOutput))
            return 0;
        if (Environment.TickCount64 < sweepAfter) return 0;
        RecoverableGenerationRetirement.RequireOrdinary();
        using var parents = new ProductCommitNamespace.Parents(container);
        var directories = Directory.EnumerateDirectories(container).Where(path =>
            Guid.TryParseExact(Path.GetFileName(path), "N", out var id) &&
            Path.GetFileName(path) == id.ToString("N")).Order(StringComparer.OrdinalIgnoreCase).ToArray();
        int count = 0;
        for (int n = 0; n < directories.Length; n++)
        {
            cancel.ThrowIfCancellationRequested();
            int i = nextDirectory % directories.Length;
            nextDirectory = (i + 1) % directories.Length;
            try { count += ReclaimDirectory(directories[i], cancel); }
            catch (Exception error) when (error is IOException or InvalidDataException or UnauthorizedAccessException
                or System.ComponentModel.Win32Exception or System.Text.Json.JsonException)
            {
                // Access errors, unsupported layouts and busy roots are deferred.
            }
        }
        sweepAfter = Environment.TickCount64 + (long)TimeSpan.FromMinutes(5).TotalMilliseconds;
        return count;
    }

    int ReclaimDirectory(string root, CancellationToken cancel)
    {
        string v1 = Path.Combine(root, ProductCommitNamespace.CommitName);
        string v2 = Path.Combine(root, ProductCompoundCheckpointWriter.AuthorityName);
        bool hasV1 = File.Exists(v1);
        bool hasV2 = File.Exists(v2);
        bool hasInflight = File.Exists(Path.Combine(root, ProductSnapshotWriteScope.Name));
        bool hasBudget = File.Exists(Path.Combine(root, ProductSnapshotBudget.Name));
        if (!hasV1 && !hasV2 && !hasInflight && !hasBudget) return 0;
        using var grant = allocation?.EnterHistoryChild(root);
        using var parents = new ProductCommitNamespace.Parents(root);
        ProductOutputPrivacy.Require(root);
        using var marker = ProductCommitNamespace.PinFile(Path.Combine(root, "OUTPUT-NONCE"));
        if (marker.Length != 32) return 0;
        var nonceBytes = new byte[32];
        marker.ReadExactly(nonceBytes);
        var nonce = Encoding.ASCII.GetString(nonceBytes);
        var output = ProductOutputCapability.CaptureOrdinary(root, nonce);
        if (allocation != null && allocation.Serial64 != output.Serial64) return 0;
        bool active = StringComparer.OrdinalIgnoreCase.Equals(root, activeOutput);
        using var writer = active ? null : ProductCommitNamespace.WriterLease(root);
        using var gate = ProductCommitNamespace.Gate(root, false, cancel);
        ProductRetirementSafety.RequireKnown(root);
        int count = 0;
        bool owned = false;
        var protectedPaths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        if (validatedReplacement != null)
            ProductIndexReclamation.Protect(validatedReplacement, protectedPaths);

        if (hasV2)
        {
            using var file = ProductCommitNamespace.PinFile(v2);
            var record = CompoundSourceRecord.Load(file);
            bool replaced = !active && ReplacedBySelected(record.Baseline.Journal, record.AppliedCursor);
            if (!replaced) ProductIndexReclamation.Protect(record, protectedPaths);
            if (BelongsToSource(record.Baseline))
            {
                owned = true;
                if (!active)
                {
                    using var directory = new ProductNamespace.Pins(root, true);
                    count += ProductIndexReclamation.ReclaimDeltas(root, source.SourceId,
                        ProductNamespace.Identity(directory.Leaf, true), protectedPaths, cancel);
                }
            }
        }

        if (hasV1)
        {
            using var file = ProductCommitNamespace.PinFile(v1);
            var (current, previous) = ProductSourceRecord.LoadCommit(file);
            protectedPaths.Add(current.SnapshotPath);
            if (previous != null) protectedPaths.Add(previous.SnapshotPath);
            if (BelongsToSource(current) && File.Exists(Path.Combine(root, "ownership-ledger.json")))
            {
                owned = true;
                var activeTickets = ProductGenerationOwnershipLedger.LoadActiveUnderGate(root, cancel);
                foreach (var ticket in activeTickets) protectedPaths.Add(ticket.Index.OriginalPath);
                foreach (var ticket in ProductGenerationOwnershipLedger.LoadArchivedUnderGate(root, cancel, 4096))
                {
                    cancel.ThrowIfCancellationRequested();
                    if (ticket.Record.Generation != current.Generation && ticket.Record.Generation != previous?.Generation &&
                        !RecoverableGenerationRetirement.WasReclaimedUnderGate(ticket) &&
                        RecoverableGenerationRetirement.ReclaimArchivedUnderGate(ticket))
                        count++;
                }
                // An already selected, reopened compacted base can replace the
                // old V1 payloads. Preserve the small seed and audit records used
                // to identify this source on subsequent startups.
                if (!hasV2 && ReplacedBySelected(current.Journal, current.Cursor))
                {
                    var selectedPaths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                    ProductIndexReclamation.Protect(validatedReplacement!, selectedPaths);
                    foreach (var ticket in activeTickets)
                    {
                        cancel.ThrowIfCancellationRequested();
                        if (!selectedPaths.Contains(ticket.Index.OriginalPath) &&
                            ticket.Record.Cursor <= validatedReplacement!.AppliedCursor && File.Exists(ticket.Index.OriginalPath) &&
                            ProductIndexReclamation.TryDelete(ticket.Index.OriginalPath, ticket.Index.Identity))
                            count++;
                    }
                }
            }
        }

        if (!hasV1 && !hasV2 && hasBudget)
        {
            owned = ProductSnapshotBudget.LoadUnderGate(root).SourceId == source.SourceId;
            if (owned && !active)
            {
                using var directory = new ProductNamespace.Pins(root, true);
                count += ProductIndexReclamation.ReclaimDeltas(root, source.SourceId,
                    ProductNamespace.Identity(directory.Leaf, true), protectedPaths, cancel);
            }
        }
        if (owned && hasInflight)
            count += ProductSnapshotWriteScope.ReclaimUnreferenced(root, protectedPaths, cancel);
        return count;
    }

    bool ReplacedBySelected(ulong journal, long cursor) =>
        validatedReplacement is { } selected && BelongsToSource(selected.Baseline) &&
        selected.Baseline.Journal == journal && selected.AppliedCursor >= cursor &&
        File.Exists(selected.Baseline.SnapshotPath);

    bool BelongsToSource(ProductSourceRecord record) =>
        record.SourceId == source.SourceId && record.Serial == source.Serial32 && record.RootId == source.RootId &&
        StringComparer.OrdinalIgnoreCase.Equals(record.Root, source.Root) &&
        StringComparer.OrdinalIgnoreCase.Equals(record.Guid, source.VolumeGuid);
}
