using System.Runtime.InteropServices;
using System.Text.Json;
using Microsoft.Win32.SafeHandles;

namespace Lertaro.Core.DriveMonitoring;

// Callers hold the pinned output namespace and its writer gate. Only a recorded
// file identity can authorize deletion, and an open query handle defers it.
internal static class ProductIndexReclamation
{
    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    static extern bool SetFileInformationByHandle(SafeFileHandle file, int infoClass, in byte delete, uint size);

    internal static bool TryDelete(string path, ProductFileIdentity expected)
    {
        const uint Delete = 0x10000, ReadAttributes = 0x80, OpenExisting = 3, OpenReparsePoint = 0x00200000;
        using var handle = Win32Api.CreateFileW(path, Delete | ReadAttributes, 0, IntPtr.Zero, OpenExisting, OpenReparsePoint, IntPtr.Zero);
        if (handle.IsInvalid) return Marshal.GetLastWin32Error() is 2 or 3;
        if (!Win32Api.GetFileInformationByHandle(handle, out var info) || info.nNumberOfLinks != 1)
            return false;
        try
        {
            if (ProductNamespace.Identity(handle, false) != expected) return false;
        }
        catch (InvalidDataException) { return false; }
        const byte DeleteOnClose = 1;
        const int FileDispositionInfo = 4;
        return SetFileInformationByHandle(handle, FileDispositionInfo, DeleteOnClose, 1);
    }

    internal static int ReclaimDeltas(string root, string sourceId, ProductFileIdentity outputId,
        HashSet<string> protectedPaths, CancellationToken cancel)
    {
        int reclaimed = 0;
        const string Suffix = ".provenance.json";
        foreach (var witnessPath in Directory.EnumerateFiles(root, "*.delta.provenance.json"))
        {
            cancel.ThrowIfCancellationRequested();
            string delta = witnessPath[..^Suffix.Length];
            string generation = Path.GetFileNameWithoutExtension(delta);
            if (protectedPaths.Contains(delta) || !Guid.TryParseExact(generation, "N", out var id)
                || delta != Path.Combine(root, id.ToString("N") + ".delta"))
                continue;
            try
            {
                ProductDeltaOutput.Provenance? proof;
                ProductFileIdentity proofId;
                using (var witness = ProductCommitNamespace.PinFile(witnessPath))
                {
                    if (witness.Length > 4096) continue;
                    proofId = ProductNamespace.Identity(witness.SafeFileHandle, false);
                    proof = JsonSerializer.Deserialize<ProductDeltaOutput.Provenance>(witness);
                }
                if (proof?.Schema != 1 || proof.Kind != "delta-inflight" || proof.SourceId != sourceId ||
                    proof.Generation != generation || proof.OutputIdentity != outputId ||
                    proof.FileIdentity.Serial64 != outputId.Serial64 || proof.Length is < 40 or > ProductDeltaOutput.MaximumBytes)
                    continue;
                if (!TryDelete(delta, proof.FileIdentity)) continue;
                TryDeleteSidecar(delta + ".source.json", sourceId, generation, delta, proof.Sha256);
                TryDeleteSidecar(Path.Combine(root, generation + ".compound.pending"), sourceId, generation, delta, proof.Sha256);
                if (TryDelete(witnessPath, proofId)) reclaimed++;
            }
            catch (Exception error) when (error is IOException or InvalidDataException or UnauthorizedAccessException or JsonException)
            {
                // An unreadable proof or a busy file can be checked again on a later pass.
            }
        }
        return reclaimed;
    }

    static void TryDeleteSidecar(string path, string sourceId, string generation, string delta, string sha)
    {
        if (!File.Exists(path)) return;
        try
        {
            ProductFileIdentity identity;
            using (var file = ProductCommitNamespace.PinFile(path))
            {
                var record = CompoundSourceRecord.Load(file);
                if (record.Baseline.SourceId != sourceId || record.Generation != generation ||
                    record.DeltaPath != delta || record.DeltaHash != sha) return;
                identity = ProductNamespace.Identity(file.SafeFileHandle, false);
            }
            TryDelete(path, identity);
        }
        catch (Exception error) when (error is IOException or InvalidDataException or JsonException or UnauthorizedAccessException) { }
    }

    internal static void Protect(CompoundSourceRecord record, HashSet<string> paths)
    {
        paths.Add(record.Baseline.SnapshotPath);
        if (record.DeltaPath != null) paths.Add(record.DeltaPath);
        if (record.Previous != null) Protect(record.Previous, paths);
    }
}
