using System.Runtime.InteropServices;
using Lertaro.Core.SearchIndex.Fzf;

using Lertaro.Core.IndexV2.Alias;

using Lertaro.Core.Indexer.NetworkDrive.Walk;
using Lertaro.Core.SearchIndex;
using Lertaro.PluginSdk.Abstractions.Plugins;
namespace Lertaro.Core.IndexV2.Persistence;

// Builds a snapshot file straight from a scanner's FileRecordStore -- no RuntimeIndex intermediate.
// Soft-deleted records are folded away, survivors are re-sorted by id (stable by input order for
// hard-link ties), names dedupe into a UTF-8 arena with per-unique masks/aliases, and parent links
// resolve against the sorted id column; unresolved parents keep their true FRN in the orphan section
// so later updates can heal them.
public static class SnapshotWriter
{
    // Every distinct per-drive cache path gets its own lock object, shared by every caller of Write
    // regardless of which FileRecordStore/LiveIndex instance they hold -- a network drive's periodic scan
    // checkpoint (NetworkIndex.FromStore, a brand-new LiveIndex each time) and its FileSystemWatcher's
    // incremental updates (PublishIncrementalUpdate, running against the drive's PREVIOUS still-live
    // LiveIndex/Snapshot) are two entirely separate objects with no lock in common, so nothing previously
    // stopped both from writing THIS SAME path's ".tmp" file at once. That's a real race, not a rare one:
    // the wider the file (a large network share takes longer to serialize), the longer the window both
    // can be mid-write at the same time, which is exactly what turned "occasionally" into "every time" on
    // large shares -- see the GitHub issue this fixes for the full failure signature (temp file "in use",
    // then File.Replace failing on the final path).
    private static readonly System.Collections.Concurrent.ConcurrentDictionary<string, object> _pathLocks =
        new(StringComparer.OrdinalIgnoreCase);

    private static object GetPathLock(string path) => _pathLocks.GetOrAdd(path, static _ => new object());

    public static void Write(FileRecordStore store, string path) => Write(store, path, false);

    // The product rebuild and full checkpoint own their scan buffers. Once the
    // writer has copied metadata it can release rows before serializing names.
    internal static void WriteProductBuild(FileRecordStore store, string path) => Write(store, path, true);

    private static void Write(FileRecordStore store, string path, bool consumeRows)
    {
        var ownedOutput = Lertaro.Core.DriveMonitoring.ProductSnapshotWriteScope.ForPath(path);
        Lertaro.Core.DriveMonitoring.ProductFileIdentity? ownedIdentity = null;
        var records = store.IndexRows;
        var order = new List<int>(records.Count);
        var nativeRows = records as NativeMftRows;
        for (var i = 0; i < records.Count; i++)
            if (!(nativeRows?.DeletedAt(i) ?? records[i].IsDeleted))
                order.Add(i);
        order.Sort((a, b) =>
        {
            var first = nativeRows?.IdAt(a) ?? records[a].Id;
            var second = nativeRows?.IdAt(b) ?? records[b].Id;
            var c = first.CompareTo(second);
            return c != 0 ? c : a.CompareTo(b);
        });
        var count = order.Count;

        var nameIds = new uint[count];
        var nativeNames = nativeRows == null ? null : NativeSnapshotNames.Collect(nativeRows, order, nameIds);
        var ordinaryNames = nativeRows == null ? new Dictionary<string, int>(StringComparer.Ordinal) : null;
        var ordinaryNamesInOrder = nativeRows == null ? new List<string>() : null;
        var flags = new ushort[count];
        var parentIndexes = new int[count];
        var ids = new UInt128[count];
        var sizes = new long[count];
        var creation = new uint[count];
        var lastWrite = new uint[count];
        var lastAccess = new uint[count];

        var totalFiles = 0;
        var totalDirs = 0;
        for (var n = 0; n < count; n++)
        {
            var input = order[n];
            var record = nativeRows?.MetadataAt(input) ?? records[input];
            if (ordinaryNames != null)
            {
                if (!ordinaryNames.TryGetValue(record.Name, out var uid))
                {
                    uid = ordinaryNames.Count;
                    ordinaryNames.Add(record.Name, uid);
                    ordinaryNamesInOrder!.Add(record.Name);
                }
                nameIds[n] = (uint)uid;
            }
            flags[n] = (ushort)record.Flags;
            ids[n] = record.Id;
            sizes[n] = record.Size;
            creation[n] = record.CreationTimeUnixSeconds;
            lastWrite[n] = record.LastWriteTimeUnixSeconds;
            lastAccess[n] = record.LastAccessTimeUnixSeconds;
            if (record.IsDirectory) totalDirs++;
            else totalFiles++;
        }
        ordinaryNames = null;

        // Exact IDs first, then the existing MFT sequence-number fallback.
        var orphanRows = new List<int>();
        var orphanFrns = new List<UInt128>();
        Dictionary<ulong, int>? recordIndexMap = null;
        for (var n = 0; n < count; n++)
        {
            var input = order[n];
            var parentId = nativeRows?.ParentAt(input) ?? records[input].ParentId;
            var parentIndex = -1;
            if (parentId != ids[n])
            {
                parentIndex = SnapshotWriterOps.ResolveParentIndexWithRecordIndexFallback(ids, parentId, ref recordIndexMap);
                if (parentIndex < 0)
                {
                    orphanRows.Add(n);
                    orphanFrns.Add(parentId);
                }
            }
            parentIndexes[n] = parentIndex;
        }
        order.Clear();
        order.TrimExcess();
        recordIndexMap = null;
        var releaseLargeScan = consumeRows && nativeRows != null && count >= 1_000_000;
        if (consumeRows && nativeRows != null)
        {
            nativeRows.ReleaseMetadata();
            if (releaseLargeScan) Lertaro.Core.DriveMonitoring.ProductLiveSourceFactory.ReleaseBulkHeap();
        }

        var uniqueCount = nativeNames?.Count ?? ordinaryNamesInOrder!.Count;
        bool NativeAscii(int uid) => nativeNames != null && NativeMftRows.IsAscii(nativeNames[uid]);
        ReadOnlySpan<char> TextName(int uid) => nativeNames != null
            ? nativeRows!.UnicodeNameAt(nativeNames[uid]) : ordinaryNamesInOrder![uid].AsSpan();
        var nameBlob = new SnapshotNameBuffer();
        var nameOffsets = new uint[uniqueCount + 1];
        var asciiBits = new ulong[(uniqueCount + 63) / 64];
        var masks = new ulong[uniqueCount];
        var aliasStarts = new int[uniqueCount + 1];
        var aliasEntryOffsets = new List<uint> { 0 };
        var aliasProviderIds = new List<byte>();
        var aliasBlob = new SnapshotNameBuffer();

        // Only non-ASCII names reach the alias providers. Keep those results for
        // one batch, and serialize all sections in the same UID order.
        const int AliasBatch = 4096;
        var batchAliases = new AliasGenerationUtf8.Result?[Math.Min(AliasBatch, uniqueCount)];
        for (var first = 0; first < uniqueCount; first += batchAliases.Length)
        {
            int length = Math.Min(batchAliases.Length, uniqueCount - first);
            Parallel.For(0, length, offset =>
            {
                var uid = first + offset;
                if (NativeAscii(uid))
                {
                    masks[uid] = FzfAlgorithm.GetCharMaskUtf8(nativeRows!.AsciiName(nativeNames![uid]));
                    return;
                }
                var name = TextName(uid);
                var mask = FzfAlgorithm.GetCharMask(name);
                if (!System.Text.Ascii.IsValid(name))
                {
                    var original = new string(name);
                    var folded = SearchTextNormalizer.Normalize(original);
                    if (!string.Equals(folded, original, StringComparison.Ordinal))
                        mask |= FzfAlgorithm.GetCharMask(folded);
                    batchAliases[offset] = AliasGenerationUtf8.Generate(original, ref mask);
                }
                masks[uid] = mask;
            });
            for (var offset = 0; offset < length; offset++)
            {
                var uid = first + offset;
                if (NativeAscii(uid))
                {
                    asciiBits[uid >> 6] |= 1UL << (uid & 63);
                    nameBlob.Append(nativeRows!.AsciiName(nativeNames![uid]));
                }
                else
                {
                    var name = TextName(uid);
                    if (System.Text.Ascii.IsValid(name)) asciiBits[uid >> 6] |= 1UL << (uid & 63);
                    nameBlob.AppendName(name);
                }
                nameOffsets[uid + 1] = (uint)nameBlob.Length;

                aliasStarts[uid] = aliasProviderIds.Count;
                if (batchAliases[offset] is not {} alias) continue;
                var start = 0;
                for (var segment = 0; segment < alias.SegmentLengths.Length; segment++)
                {
                    var segmentLength = alias.SegmentLengths[segment];
                    aliasBlob.Append(alias.Bytes.AsSpan(start, segmentLength));
                    start += segmentLength;
                    aliasEntryOffsets.Add((uint)aliasBlob.Length);
                    aliasProviderIds.Add(alias.ProviderIds[segment]);
                }
                batchAliases[offset] = null;
            }
        }
        aliasStarts[uniqueCount] = aliasProviderIds.Count;
        if (consumeRows) store.ReleaseScanRows();
        nativeNames = null;
        ordinaryNamesInOrder = null;
        if (releaseLargeScan) Lertaro.Core.DriveMonitoring.ProductLiveSourceFactory.ReleaseBulkHeap();

        var childStarts = new int[count + 1];
        for (var n = 0; n < count; n++)
            if (parentIndexes[n] >= 0)
                childStarts[parentIndexes[n] + 1]++;
        for (var n = 0; n < count; n++)
            childStarts[n + 1] += childStarts[n];
        var children = new int[childStarts[count]];
        var childCursor = new int[count];
        Array.Copy(childStarts, childCursor, count);
        for (var n = 0; n < count; n++)
            if (parentIndexes[n] >= 0)
                children[childCursor[parentIndexes[n]]++] = n;

        var recursiveSizes = SnapshotWriterOps.BuildRecursiveSizes(ids, flags, sizes, parentIndexes, store.RootId, childCursor);

        var uidStarts = new int[uniqueCount + 1];
        for (var n = 0; n < count; n++)
            uidStarts[nameIds[n] + 1]++;
        for (var n = 0; n < uniqueCount; n++)
            uidStarts[n + 1] += uidStarts[n];
        var uidRows = new int[count];
        var uidCursor = childCursor;
        Array.Copy(uidStarts, uidCursor, uniqueCount);
        for (var n = 0; n < count; n++)
            uidRows[uidCursor[nameIds[n]]++] = n;

        var meta = new SnapshotFormat.Meta
        {
            SourceKey = store.SourceKey,
            SourceRoot = PathHelpers.BuildSourceRoot(store.SourceKey),
            SourceKind = store.SourceKind,
            IdKind = store.IdKind,
            FileSystemType = store.FileSystemType,
            VolumeSerialNumber = store.VolumeSerialNumber,
            RootId = store.RootId,
            JournalId = store.JournalId,
            NextUsn = store.NextUsn,
            RowCount = count,
            UniqueCount = uniqueCount,
            NameBlobLength = (int)nameBlob.Length,
            ChildrenLength = children.Length,
            AliasEntryCount = aliasProviderIds.Count,
            AliasBlobLength = (int)aliasBlob.Length,
            OrphanCount = orphanRows.Count,
            TotalFiles = totalFiles,
            TotalDirs = totalDirs,
            IsComplete = store.IsComplete,
            ExclusionRulesFingerprint = store.ExclusionRulesFingerprint,
            // Stamped fresh on every write (not carried over from `store`) -- this is exactly the
            // moment every unique name's aliases just got (re)generated above, via whatever alias
            // providers are installed right now.
            AliasProvidersFingerprint = AliasProviderRegistry.ComputeProvidersFingerprint(),
            LastUpdated = store.LastUpdated,
        };

        // FileStream(..., FileMode.Create) never creates missing parent directories itself -- on a truly
        // fresh machine (no prior run has ever written here), %ProgramData%\Lertaro\indexes doesn't
        // exist yet (only Logger.cs creates its own log directory, a separate sibling path), so the very
        // first snapshot write of the session would otherwise fail with DirectoryNotFoundException.
        var directory = Path.GetDirectoryName(path);
        if (ownedOutput == null && !string.IsNullOrEmpty(directory))
            Directory.CreateDirectory(directory);

        // Compute exactly the same small header/layout before creating any disk snapshot.
        using (var header = new MemoryStream()) {
            using var headerWriter = new BinaryWriter(header, SnapshotFormat.NameEncoding, leaveOpen: true);
            SnapshotFormat.WriteHeader(headerWriter, meta);SnapshotFormat.FinishHeader(header, meta);
        }
        var offsets = SnapshotFormat.ComputeSectionOffsets(meta, out var totalLength);
        using var storage = ownedOutput != null ? Lertaro.Core.DriveMonitoring.ProductSnapshotWriteScope.Reserve(path,totalLength) : null;
        var temp = path + ".tmp";
        // Serializes the temp-write-then-replace sequence per target path -- see GetPathLock's own
        // comment for why two entirely unrelated LiveIndex instances can otherwise both be mid-write to
        // this exact temp file at once.
        lock (GetPathLock(path))
        {
            using (var stream = new FileStream(temp, ownedOutput == null ? FileMode.Create : FileMode.CreateNew, FileAccess.Write, FileShare.None, 1 << 20))
            {
                if (ownedOutput != null) ownedIdentity = Lertaro.Core.DriveMonitoring.ProductSnapshotWriteScope.Record(ownedOutput, path, stream);
                using var writer = new BinaryWriter(stream, SnapshotFormat.NameEncoding, leaveOpen: true);
                SnapshotFormat.WriteHeader(writer, meta);
                SnapshotFormat.FinishHeader(stream, meta);
                if (ownedOutput != null && Lertaro.Core.DriveMonitoring.ProductSnapshotWriteScope.TestFault is {} fault) { stream.Flush(true); fault("after_header"); }


                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.NameIds, MemoryMarshal.AsBytes(nameIds));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.Flags, MemoryMarshal.AsBytes(flags));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.ParentIndexes, MemoryMarshal.AsBytes(parentIndexes));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.UniqueMasks, MemoryMarshal.AsBytes(masks));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.NameOffsets, MemoryMarshal.AsBytes(nameOffsets));
                nameBlob.WriteSection(stream, offsets, SnapshotSection.NameBlob);
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.Ids, MemoryMarshal.AsBytes(ids));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.Sizes, MemoryMarshal.AsBytes(sizes));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.RecursiveSizes, MemoryMarshal.AsBytes(recursiveSizes));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.CreationTimes, MemoryMarshal.AsBytes(creation));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.LastWriteTimes, MemoryMarshal.AsBytes(lastWrite));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.LastAccessTimes, MemoryMarshal.AsBytes(lastAccess));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.ChildStarts, MemoryMarshal.AsBytes(childStarts));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.Children, MemoryMarshal.AsBytes(children));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.UidStarts, MemoryMarshal.AsBytes(uidStarts));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.UidRows, MemoryMarshal.AsBytes(uidRows));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.AliasStarts, MemoryMarshal.AsBytes(aliasStarts));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.AliasEntryOffsets, MemoryMarshal.AsBytes(CollectionsMarshal.AsSpan(aliasEntryOffsets)));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.AliasProviderIds, CollectionsMarshal.AsSpan(aliasProviderIds));
                aliasBlob.WriteSection(stream, offsets, SnapshotSection.AliasBlob);
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.OrphanRows, MemoryMarshal.AsBytes(CollectionsMarshal.AsSpan(orphanRows)));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.OrphanFrns, MemoryMarshal.AsBytes(CollectionsMarshal.AsSpan(orphanFrns)));
                SnapshotWriterOps.WriteSection(stream, offsets, SnapshotSection.UniqueAsciiBits, MemoryMarshal.AsBytes(asciiBits));
                stream.SetLength(totalLength);
                // Disposing the stream flushes to the OS cache, not to the platter, and the File.Replace
                // that follows is a namespace operation that can reach the disk first -- a power loss
                // then leaves the live path pointing at a zero-length or torn snapshot.
                stream.Flush(flushToDisk: true);
            }

            if (ownedOutput != null) {
                Lertaro.Core.DriveMonitoring.ProductSnapshotWriteScope.TestFault?.Invoke("before_move");
                File.Move(temp, path, false);
                using var finalPin = Lertaro.Core.DriveMonitoring.ProductCommitNamespace.PinFile(path);
                if (Lertaro.Core.DriveMonitoring.ProductNamespace.Identity(finalPin.SafeFileHandle, false) != ownedIdentity)
                    throw new InvalidDataException("inflight_published_identity_changed");
            }
            else FileRecordStoreReplaceHelper.ReplaceWithRetry(temp, path, SnapshotWriterOps.TryDelete);
        }
    }

    internal static int FirstRowForId(UInt128[] ids, UInt128 id) => SnapshotWriterOps.FirstRowForId(ids, id);
}
