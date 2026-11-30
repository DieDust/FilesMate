namespace Lertaro.Core.DriveMonitoring;

// A container holds all of the selected volumes, including old generations and
// interrupted writes. Keep the same lock until the new payload has been flushed.
internal static class ProductIndexStorage
{
    internal const long LimitBytes = 1792L * 1024 * 1024;
    const long MetadataReserveBytes = 8L * 1024 * 1024;
    internal const string LimitReached = "index_storage_limit";

    internal static IDisposable? Reserve(string output, long bytes)
    {
        string? parent = ProductSelectedOutput.StorageContainerFor(output);
        if (parent == null && ProductOutputPrivacy.IsLocal(output))
        {
            string local = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
            string expected = Path.Combine(local, "FilesMateRust", "lertaro-sources");
            if (StringComparer.OrdinalIgnoreCase.Equals(expected, Path.GetDirectoryName(output))) parent = expected;
        }
        return parent == null ? null : ReserveContainer(parent, bytes, LimitBytes);
    }

    internal static IDisposable ReserveContainer(string parent, long bytes, long limit)
    {
        RecoverableGenerationRetirement.RequireOrdinary();
        using var parents = new ProductCommitNamespace.Parents(parent);
        ProductOutputPrivacy.RequireAcl(parent);
        var gate = ProductCommitNamespace.StorageGate(parent);
        try
        {
            if (bytes <= 0 || bytes > limit - MetadataReserveBytes)
                throw new InvalidDataException(LimitReached);
            long remaining = limit - MetadataReserveBytes - bytes;
            int directories = 0;
            CountDirectory(parent, 0, ref remaining, ref directories);
            return gate;
        }
        catch { gate.Dispose(); throw; }
    }

    static void CountDirectory(string path, int depth, ref long remaining, ref int directories)
    {
        if (++directories > 4096 || depth > 8) throw new InvalidDataException("index_storage_unknown");
        using var pins = new ProductCommitNamespace.Parents(path);
        foreach (var entry in new DirectoryInfo(path).EnumerateFileSystemInfos())
        {
            if ((entry.Attributes & FileAttributes.ReparsePoint) != 0)
                throw new InvalidDataException("index_storage_unknown");
            if (entry is DirectoryInfo directory)
                CountDirectory(directory.FullName, depth + 1, ref remaining, ref directories);
            else if (entry is FileInfo file)
            {
                if (file.Length > remaining) throw new InvalidDataException(LimitReached);
                remaining -= file.Length;
            }
        }
    }
}
