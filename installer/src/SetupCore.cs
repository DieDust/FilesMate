using System;
using System.Collections.Generic;
using System.IO;
using System.IO.Compression;
using System.Linq;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Security.Cryptography;
using System.Text;

namespace FilesMate.Setup
{
    [DataContract]
    public sealed class PackageManifest
    {
        [DataMember(Name = "schema", Order = 1)] public int Schema { get; set; }
        [DataMember(Name = "product_id", Order = 2)] public string ProductId { get; set; }
        [DataMember(Name = "version", Order = 3)] public string Version { get; set; }
        [DataMember(Name = "files", Order = 4)] public List<PackageFile> Files { get; set; }
    }

    [DataContract]
    public sealed class PackageFile
    {
        [DataMember(Name = "path", Order = 1)] public string Path { get; set; }
        [DataMember(Name = "size", Order = 2)] public long Size { get; set; }
        [DataMember(Name = "sha256", Order = 3)] public string Sha256 { get; set; }
    }

    [DataContract]
    internal sealed class OwnerMarker
    {
        [DataMember(Name = "schema", Order = 1)] public int Schema { get; set; }
        [DataMember(Name = "product_id", Order = 2)] public string ProductId { get; set; }
        [DataMember(Name = "version", Order = 3)] public string Version { get; set; }
        [DataMember(Name = "install_root", Order = 4)] public string InstallRoot { get; set; }
        [DataMember(Name = "profile_root", Order = 5)] public string ProfileRoot { get; set; }
        [DataMember(Name = "manifest_sha256", Order = 6)] public string ManifestSha256 { get; set; }
        [DataMember(Name = "files", Order = 7)] public List<OwnedFile> Files { get; set; }

        // Granted by Setup after qualifying the exact file table.
        internal bool HasVerifiedTrayExit { get; set; }
    }

    [DataContract]
    internal sealed class OwnedFile
    {
        [DataMember(Name = "path", Order = 1)] public string Path { get; set; }
        [DataMember(Name = "sha256", Order = 2)] public string Sha256 { get; set; }
    }

    public static class SetupCore
    {
        public const string MarkerFileName = ".filesmate-test-beta-owner.json";
        public const long MaxEmbeddedPayloadBytes = 536870912L;
        private const long MaxExpandedPayloadBytes = 2147483648L;
        private const long MaxFileBytes = 536870912L;
        private const int MaxFileCount = 10000;

        public static PackageManifest VerifyAndExtract(byte[] archiveBytes, byte[] manifestBytes,
            string expectedArchiveSha256, string expectedManifestSha256, string expectedProductId,
            string stageDirectory, Action<int, string> afterExtractForTest)
        {
            return VerifyAndExtractCore(archiveBytes, manifestBytes, expectedArchiveSha256,
                expectedManifestSha256, expectedProductId, stageDirectory, afterExtractForTest, null);
        }

        internal static PackageManifest VerifyAndExtractWithAttributeProbe(byte[] archiveBytes, byte[] manifestBytes,
            string expectedArchiveSha256, string expectedManifestSha256, string expectedProductId,
            string stageDirectory, Func<string, FileAttributes?> attributeProbe)
        {
            return VerifyAndExtractCore(archiveBytes, manifestBytes, expectedArchiveSha256,
                expectedManifestSha256, expectedProductId, stageDirectory, null, attributeProbe);
        }

        private static PackageManifest VerifyAndExtractCore(byte[] archiveBytes, byte[] manifestBytes,
            string expectedArchiveSha256, string expectedManifestSha256, string expectedProductId,
            string stageDirectory, Action<int, string> afterExtractForTest,
            Func<string, FileAttributes?> attributeProbe)
        {
            if (archiveBytes == null) throw new ArgumentNullException("archiveBytes");
            if (manifestBytes == null) throw new ArgumentNullException("manifestBytes");
            if (archiveBytes.LongLength > MaxEmbeddedPayloadBytes) throw new InvalidDataException("Payload archive is too large.");
            if (manifestBytes.Length > 1048576) throw new InvalidDataException("Package manifest is too large.");
            RequireSha256(expectedArchiveSha256, "expected archive SHA-256");
            if (!FixedTimeHexEquals(expectedArchiveSha256, Sha256(archiveBytes)))
                throw new InvalidDataException("Payload archive SHA-256 does not match the compiled build identity.");

            PackageManifest manifest = VerifyManifest(manifestBytes, expectedManifestSha256, expectedProductId);
            string stage = NormalizeFullPath(stageDirectory);
            if (IsVolumeRoot(stage)) throw new InvalidDataException("A volume root cannot be used as a staging directory.");
            if (Directory.Exists(stage) || File.Exists(stage)) throw new IOException("Staging path already exists.");
            EnsureNoReparsePointsInExistingPath(Path.GetDirectoryName(stage), attributeProbe);

            List<ZipArchiveEntry> entries;
            using (MemoryStream archiveStream = new MemoryStream(archiveBytes, false))
            using (ZipArchive archive = new ZipArchive(archiveStream, ZipArchiveMode.Read, false))
            {
                entries = archive.Entries.ToList();
                ValidateArchiveEntries(entries, manifest);
                VerifyEntryContent(entries, manifest);
                try
                {
                    Directory.CreateDirectory(stage);
                    EnsureNoReparsePointsInExistingPath(stage, attributeProbe);
                    Dictionary<string, ZipArchiveEntry> byPath = entries.ToDictionary(
                        e => NormalizeArchivePath(e.FullName), StringComparer.OrdinalIgnoreCase);
                    int index = 0;
                    foreach (PackageFile file in manifest.Files)
                    {
                        string destination = ResolveBeneath(stage, file.Path);
                        EnsureDirectoryChain(stage, Path.GetDirectoryName(destination), null);
                        EnsureNoReparsePointsInExistingPath(Path.GetDirectoryName(destination), attributeProbe);
                        using (Stream input = byPath[file.Path].Open())
                        using (FileStream output = new FileStream(destination, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                        {
                            CopyBounded(input, output, file.Size);
                            output.Flush(true);
                        }
                        if (!FixedTimeHexEquals(file.Sha256, Sha256File(destination)))
                            throw new InvalidDataException("Extracted file hash mismatch: " + file.Path);
                        index++;
                        if (afterExtractForTest != null) afterExtractForTest(index, file.Path);
                    }
                }
                catch
                {
                    DeleteOwnedTree(stage);
                    throw;
                }
            }
            return manifest;
        }

        public static string InstallVerifiedPayload(string stageDirectory, string targetDirectory,
            PackageManifest manifest, string manifestSha256, string productId, string profileRoot,
            Action<int, string> afterInstallForTest)
        {
            return InstallVerifiedPayload(stageDirectory, targetDirectory, manifest, manifestSha256,
                productId, profileRoot, afterInstallForTest, null, null);
        }

        public static string InstallVerifiedPayload(string stageDirectory, string targetDirectory,
            PackageManifest manifest, string manifestSha256, string productId, string profileRoot,
            Action<int, string> afterInstallForTest, Action beforeCommit, Action rollbackExternalEffects)
        {
            if (manifest == null) throw new ArgumentNullException("manifest");
            RequireSha256(manifestSha256, "manifest SHA-256");
            ValidateManifest(manifest, productId);

            string stage = NormalizeFullPath(stageDirectory);
            string target = NormalizeFullPath(targetDirectory);
            if (IsVolumeRoot(target)) throw new InvalidDataException("Choose a non-root install folder.");
            RejectProtectedInstallRoot(target);
            if (IsSameOrChild(stage, target) || IsSameOrChild(target, stage))
                throw new InvalidDataException("The install and staging folders must be separate.");
            string requestedProfile = NormalizeFullPath(profileRoot);
            if (IsSameOrChild(requestedProfile, target) || IsSameOrChild(target, requestedProfile))
                throw new InvalidDataException("The profile and install folders must remain separate.");
            string targetParent = Path.GetDirectoryName(target);
            if (!Directory.Exists(targetParent)) throw new DirectoryNotFoundException("Choose an existing parent folder for the installation.");
            EnsureNoReparsePointsInExistingPath(targetParent);
            EnsureNoReparsePointsInExistingPath(stage);
            EnsureStageMatchesManifest(stage, manifest);

            // Keep the owner read and replacement under the same per-target setup lock.
            using (var executableGate = new ExecutableGate(target))
                return InstallVerifiedTarget(stage, target, manifest, manifestSha256, productId, requestedProfile,
                    afterInstallForTest, beforeCommit, rollbackExternalEffects, executableGate);
        }

        private static string InstallVerifiedTarget(string stage, string target, PackageManifest manifest,
            string manifestSha256, string productId, string requestedProfile, Action<int, string> afterInstallForTest,
            Action beforeCommit, Action rollbackExternalEffects, ExecutableGate executableGate)
        {
            bool targetExisted = Directory.Exists(target);
            if (File.Exists(target)) throw new IOException("Install path is an existing file.");
            if (targetExisted) EnsureNoReparsePointsInExistingPath(target);

            string markerPath = Path.Combine(target, MarkerFileName);
            byte[] oldMarkerBytes = null;
            OwnerMarker oldMarker = null;
            Dictionary<string, OwnedFile> oldFiles = new Dictionary<string, OwnedFile>(StringComparer.OrdinalIgnoreCase);
            if (targetExisted && File.Exists(markerPath))
            {
                EnsureNoReparsePointsInExistingPath(markerPath);
                oldMarkerBytes = File.ReadAllBytes(markerPath);
                oldMarker = DeserializeOwner(oldMarkerBytes);
                ValidateOwnerMarker(oldMarker, target, productId);
                SetupReleaseVersion.RequireNotOlder(oldMarker.Version, manifest.Version);
                foreach (OwnedFile item in oldMarker.Files)
                {
                    ValidateRelativeFilePath(item.Path);
                    RequireSha256(item.Sha256, "owner marker file SHA-256");
                    if (oldFiles.ContainsKey(item.Path)) throw new InvalidDataException("Duplicate path in prior owner marker.");
                    oldFiles.Add(item.Path, item);
                }
                ValidateOwnedPathSet(oldFiles.Keys);
            }
            else if (targetExisted && Directory.EnumerateFileSystemEntries(target).Any())
            {
                throw new IOException(UnownedDirectoryMessage(target));
            }

            string effectiveProfile = oldMarker == null ? requestedProfile : NormalizeFullPath(oldMarker.ProfileRoot);
            // Revalidate the freshly read owner at the actual installation boundary.
            // A successful UI preflight is not authority to follow a changed profile binding.
            if (!String.Equals(effectiveProfile, requestedProfile, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("The saved profile path changed or does not match this installation channel; nothing has been modified.");
            EnsureNoReparsePointsInExistingPath(effectiveProfile);
            if (IsSameOrChild(effectiveProfile, target) || IsSameOrChild(target, effectiveProfile))
                throw new InvalidDataException("The saved profile path overlaps the install folder.");

            Dictionary<string, PackageFile> newFiles = manifest.Files.ToDictionary(f => f.Path, StringComparer.OrdinalIgnoreCase);
            // This Framework runtime still uses MAX_PATH for copies/rollback siblings.
            // Reject before mutating an installation rather than discover it during rollback.
            RequireTargetPathLength(target, oldFiles.Keys.Concat(manifest.Files.Select(f => f.Path)));
            PreflightTarget(target, manifest.Files, oldFiles);
            // Recheck all owned/package executable names immediately before transaction writes.
            // This is a fail-closed mitigation, not an application-wide process launch lock.
            InstallDiscovery.RequireClosedProcesses(target, oldFiles.Keys.Concat(manifest.Files.Select(f => f.Path)));

            string tempBase = Path.GetTempPath();
            EnsureNoReparsePointsInExistingPath(tempBase);
            string transaction = Path.Combine(tempBase, "FilesMate-Setup-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(transaction);
            string backupRoot = Path.Combine(transaction, "backup");
            string stagedBackupRoot = Path.Combine(transaction, "staged");
            Directory.CreateDirectory(backupRoot);
            Directory.CreateDirectory(stagedBackupRoot);
            string backupMarker = Path.Combine(transaction, "old-owner.json");
            if (oldMarkerBytes != null) File.WriteAllBytes(backupMarker, oldMarkerBytes);

            Dictionary<string, string> backups = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            Dictionary<string, string> originalHashes = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            HashSet<string> changedPaths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            List<string> createdDirectories = new List<string>();
            bool markerCommitted = false;
            bool targetCreated = false;
            bool externalEffectsStarted = false;
            bool cleanupTransaction = false;
            byte[] newMarkerBytes = null;
            try
            {
                if (!Directory.Exists(target))
                {
                    Directory.CreateDirectory(target);
                    targetCreated = true;
                    EnsureNoReparsePointsInExistingPath(target);
                }
                foreach (OwnedFile old in oldFiles.Values)
                {
                    string source = ResolveBeneath(target, old.Path);
                    if (File.Exists(source))
                    {
                        EnsureNoReparsePointsInExistingPath(source);
                        string actualHash = Sha256File(source);
                        if (!FixedTimeHexEquals(old.Sha256, actualHash))
                            throw new IOException("An owned file was changed outside setup; refusing to overwrite it: " + old.Path);
                        string backup = ResolveBeneath(backupRoot, old.Path);
                        Directory.CreateDirectory(Path.GetDirectoryName(backup));
                        File.Copy(source, backup, false);
                        backups.Add(old.Path, backup);
                        originalHashes.Add(old.Path, actualHash);
                    }
                }

                // All old executable images are gated before the first payload mutation.
                // A process restarted during backup causes acquisition to fail, with no replacement.
                foreach (var old in oldFiles.Values.Where(f => ExecutableGate.IsExecutable(f.Path))) {
                    string ownedExe = ResolveBeneath(target, old.Path);
                    if (File.Exists(ownedExe)) executableGate.Acquire(ownedExe, old.Sha256);
                }
                InstallDiscovery.RequireClosedProcesses(target, oldFiles.Keys.Concat(manifest.Files.Select(f => f.Path)), executableGate);
                int installedCount = 0;
                foreach (PackageFile item in manifest.Files)
                {
                    string destination = ResolveBeneath(target, item.Path);
                    EnsureDirectoryChain(target, Path.GetDirectoryName(destination), createdDirectories);
                    EnsureNoReparsePointsInExistingPath(Path.GetDirectoryName(destination));
                    string staged = ResolveBeneath(stage, item.Path);
                    string siblingTemp = destination + ".fm-" + Guid.NewGuid().ToString("N") + ".tmp";
                    try
                    {
                        using (FileStream input = new FileStream(staged, FileMode.Open, FileAccess.Read, FileShare.Read))
                        using (FileStream output = new FileStream(siblingTemp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                        {
                            CopyBounded(input, output, item.Size);
                            output.Flush(true);
                        }
                        if (!FixedTimeHexEquals(item.Sha256, Sha256File(siblingTemp)))
                            throw new InvalidDataException("Staged file changed after verification: " + item.Path);
                        if (ExecutableGate.IsExecutable(destination)) {
                            executableGate.Publish(siblingTemp, destination, item.Sha256);
                        }
                        else if (File.Exists(destination))
                        {
                            EnsureNoReparsePointsInExistingPath(destination);
                            File.Replace(siblingTemp, destination, null, true);
                        }
                        else
                        {
                            try { File.Move(siblingTemp, destination); }
                            catch (Exception ex) { throw new IOException("Could not place owned payload file at " + destination + " from " + siblingTemp + ".", ex); }
                        }
                    }
                    finally
                    {
                        if (File.Exists(siblingTemp)) File.Delete(siblingTemp);
                    }
                    changedPaths.Add(item.Path);
                    installedCount++;
                    if (afterInstallForTest != null) afterInstallForTest(installedCount, item.Path);
                }

                foreach (OwnedFile old in oldFiles.Values)
                {
                    if (newFiles.ContainsKey(old.Path)) continue;
                    string stale = ResolveBeneath(target, old.Path);
                    if (!File.Exists(stale)) continue;
                    EnsureNoReparsePointsInExistingPath(stale);
                    if (!FixedTimeHexEquals(old.Sha256, executableGate.Hash(stale)))
                        throw new IOException("A stale owned file was changed outside setup; refusing to remove it: " + old.Path);
                    if (ExecutableGate.IsExecutable(stale)) executableGate.Remove(stale); else File.Delete(stale);
                    changedPaths.Add(old.Path);
                }

                OwnerMarker marker = new OwnerMarker();
                marker.Schema = 2;
                marker.ProductId = productId;
                marker.Version = manifest.Version;
                marker.InstallRoot = target;
                marker.ProfileRoot = effectiveProfile;
                marker.ManifestSha256 = manifestSha256.ToLowerInvariant();
                marker.Files = manifest.Files.Select(f => new OwnedFile { Path = f.Path, Sha256 = f.Sha256.ToLowerInvariant() }).ToList();
                newMarkerBytes = Serialize(marker);
                if (beforeCommit != null)
                {
                    externalEffectsStarted = true;
                    beforeCommit();
                }
                string markerTemp = markerPath + ".fm-" + Guid.NewGuid().ToString("N") + ".tmp";
                try
                {
                    File.WriteAllBytes(markerTemp, newMarkerBytes);
                    if (File.Exists(markerPath))
                    {
                        EnsureNoReparsePointsInExistingPath(markerPath);
                        File.Replace(markerTemp, markerPath, null, true);
                    }
                    else File.Move(markerTemp, markerPath);
                }
                finally { if (File.Exists(markerTemp)) File.Delete(markerTemp); }
                markerCommitted = true;
                CleanupEmptyDirectories(createdDirectories);
                cleanupTransaction = true;
                return effectiveProfile;
            }
            catch (Exception installError)
            {
                List<string> externalErrors = new List<string>();
                if (externalEffectsStarted && rollbackExternalEffects != null)
                {
                    try { rollbackExternalEffects(); }
                    catch (Exception ex) { externalErrors.Add("external setup state: " + ex.Message); }
                }
                List<string> rollbackErrors;
                try
                {
                    rollbackErrors = Rollback(target, markerPath, oldMarkerBytes, newMarkerBytes,
                        markerCommitted, changedPaths, manifest.Files, oldFiles, backups, originalHashes,
                        createdDirectories, targetCreated, executableGate);
                }
                catch (Exception ex) { rollbackErrors = new List<string> { "payload rollback: " + ex.Message }; }
                bool payloadRollbackFailed = rollbackErrors.Count != 0;
                rollbackErrors.InsertRange(0, externalErrors);
                if (rollbackErrors.Count != 0) {
                    if (payloadRollbackFailed) rollbackErrors.AddRange(executableGate.WithholdOnIncompleteRollback());
                    throw new IOException("Install failed and rollback was incomplete. Recovery files preserved at: " +
                        transaction + ". Do not delete this directory. Errors: " + String.Join(" | ", rollbackErrors.ToArray()), installError);
                }
                cleanupTransaction = true;
                throw;
            }
            finally
            {
                if (cleanupTransaction) DeleteOwnedTree(transaction);
            }
        }

        public static void ValidateRelativeFilePath(string relativePath)
        {
            if (String.IsNullOrEmpty(relativePath)) throw new InvalidDataException("Empty package path.");
            if (relativePath.Length > 240) throw new InvalidDataException("Package path is too long.");
            if (relativePath[0] == '/' || relativePath[0] == '\\' || relativePath.IndexOf('\\') >= 0 ||
                relativePath.IndexOf(':') >= 0 || Path.IsPathRooted(relativePath))
                throw new InvalidDataException("Rooted or non-portable package path: " + relativePath);
            string[] parts = relativePath.Split('/');
            if (parts.Length == 0) throw new InvalidDataException("Invalid package path.");
            foreach (string part in parts)
            {
                if (part.Length == 0 || part == "." || part == "..") throw new InvalidDataException("Unsafe package path segment: " + relativePath);
                if (part[part.Length - 1] == '.' || part[part.Length - 1] == ' ') throw new InvalidDataException("Windows-ambiguous package path: " + relativePath);
                for (int i = 0; i < part.Length; i++)
                {
                    char c = part[i];
                    if (c < 32 || c == '<' || c == '>' || c == '"' || c == '|' || c == '?' || c == '*')
                        throw new InvalidDataException("Invalid Windows file name: " + relativePath);
                }
                string baseName = part.Split('.')[0].TrimEnd(' ', '.').ToUpperInvariant();
                if (baseName == "CON" || baseName == "PRN" || baseName == "AUX" || baseName == "NUL" ||
                    baseName == "CLOCK$" || IsNumberedDevice(baseName, "COM") || IsNumberedDevice(baseName, "LPT"))
                    throw new InvalidDataException("Reserved Windows device name: " + relativePath);
            }
            if (String.Equals(relativePath, MarkerFileName, StringComparison.OrdinalIgnoreCase) ||
                relativePath.StartsWith(MarkerFileName + "/", StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("Package path conflicts with the setup ownership marker.");
        }

        public static void EnsureNoReparsePointsInExistingPath(string path)
        {
            EnsureNoReparsePointsInExistingPath(path, null);
        }

        private static void EnsureNoReparsePointsInExistingPath(string path, Func<string, FileAttributes?> attributeProbe)
        {
            string full = NormalizeFullPath(path);
            string root = Path.GetPathRoot(full);
            string current = root;
            string remainder = full.Substring(root.Length);
            string[] parts = remainder.Split(new char[] { Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar }, StringSplitOptions.RemoveEmptyEntries);
            foreach (string part in parts)
            {
                current = Path.Combine(current, part);
                FileAttributes? probed = attributeProbe == null
                    ? ((!File.Exists(current) && !Directory.Exists(current)) ? (FileAttributes?)null : File.GetAttributes(current))
                    : attributeProbe(current);
                if (!probed.HasValue) continue;
                FileAttributes attributes = probed.Value;
                if ((attributes & FileAttributes.ReparsePoint) != 0)
                    throw new IOException("Reparse point in a setup path: " + current);
            }
        }

        internal const string TargetPathLengthMessage = "安装路径太长，请选择层级更少的文件夹。";

        internal static bool TargetPathLengthFits(string target, IEnumerable<string> relativePaths)
        {
            return relativePaths.All(relative => ResolveBeneath(target, relative).Length + 64 < 260);
        }

        internal static void RequireTargetPathLength(string target, IEnumerable<string> relativePaths)
        {
            if (!TargetPathLengthFits(target, relativePaths)) throw new IOException(TargetPathLengthMessage);
        }

        internal static PackageManifest VerifyManifest(byte[] bytes, string expectedSha256, string productId)
        {
            if (bytes == null) throw new ArgumentNullException("bytes");
            if (bytes.Length > 1048576) throw new InvalidDataException("Package manifest is too large.");
            RequireSha256(expectedSha256, "expected manifest SHA-256");
            if (!FixedTimeHexEquals(expectedSha256, Sha256(bytes)))
                throw new InvalidDataException("Manifest SHA-256 does not match the compiled build identity.");
            PackageManifest manifest = DeserializeManifest(bytes);
            ValidateManifest(manifest, productId);
            return manifest;
        }

        public static string Sha256(byte[] bytes)
        {
            using (SHA256 algorithm = SHA256.Create())
                return ToHex(algorithm.ComputeHash(bytes));
        }

        public static string Sha256File(string path)
        {
            using (SHA256 algorithm = SHA256.Create())
            using (FileStream stream = File.OpenRead(path))
                return ToHex(algorithm.ComputeHash(stream));
        }

        public static void CleanupOwnedStagingDirectory(string stageDirectory)
        {
            string stage = NormalizeFullPath(stageDirectory);
            string temp = NormalizeFullPath(Path.GetTempPath());
            string expectedPrefix = temp.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar) + Path.DirectorySeparatorChar;
            if (!stage.StartsWith(expectedPrefix, StringComparison.OrdinalIgnoreCase) ||
                !Path.GetFileName(stage).StartsWith("FilesMate-Setup-Stage-", StringComparison.Ordinal))
                throw new IOException("Refusing to clean a path not owned by this setup staging operation.");
            EnsureNoReparsePointsInExistingPath(Path.GetDirectoryName(stage));
            DeleteOwnedTree(stage);
        }

        public static byte[] SerializeManifest(PackageManifest manifest)
        {
            return Serialize(manifest);
        }

        private static void ValidateManifest(PackageManifest manifest, string expectedProductId)
        {
            if (manifest == null || manifest.Schema != 1) throw new InvalidDataException("Unsupported package manifest schema.");
            if (String.IsNullOrWhiteSpace(manifest.ProductId) || !String.Equals(manifest.ProductId, expectedProductId, StringComparison.Ordinal))
                throw new InvalidDataException("Package product ID does not match this setup.");
            if (String.IsNullOrWhiteSpace(manifest.Version) || manifest.Version.Length > 80)
                throw new InvalidDataException("Invalid package version.");
            foreach (char c in manifest.Version)
                if (!(Char.IsLetterOrDigit(c) || c == '.' || c == '_' || c == '+' || c == '-'))
                    throw new InvalidDataException("Package version contains unsupported characters.");
            if (manifest.Files == null || manifest.Files.Count == 0 || manifest.Files.Count > MaxFileCount)
                throw new InvalidDataException("Invalid package file count.");
            HashSet<string> names = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            long total = 0;
            foreach (PackageFile item in manifest.Files)
            {
                if (item == null) throw new InvalidDataException("Null package file record.");
                ValidateRelativeFilePath(item.Path);
                RequireSha256(item.Sha256, "package file SHA-256");
                if (item.Size < 0 || item.Size > MaxFileBytes) throw new InvalidDataException("Invalid package file size: " + item.Path);
                if (!names.Add(item.Path)) throw new InvalidDataException("Duplicate package path: " + item.Path);
                checked { total += item.Size; }
                if (total > MaxExpandedPayloadBytes) throw new InvalidDataException("Unpacked payload is too large.");
            }
            foreach (string name in names)
            {
                string[] parts = name.Split('/');
                string prefix = "";
                for (int i = 0; i < parts.Length - 1; i++)
                {
                    prefix = prefix.Length == 0 ? parts[i] : prefix + "/" + parts[i];
                    if (names.Contains(prefix)) throw new InvalidDataException("A package file conflicts with a parent directory: " + prefix + " / " + name);
                }
            }
        }

        private static void ValidateArchiveEntries(List<ZipArchiveEntry> entries, PackageManifest manifest)
        {
            if (entries.Count != manifest.Files.Count) throw new InvalidDataException("Payload archive contains missing or unlisted entries.");
            Dictionary<string, ZipArchiveEntry> names = new Dictionary<string, ZipArchiveEntry>(StringComparer.OrdinalIgnoreCase);
            foreach (ZipArchiveEntry entry in entries)
            {
                string name = NormalizeArchivePath(entry.FullName);
                ValidateRelativeFilePath(name);
                if (entry.FullName.EndsWith("/", StringComparison.Ordinal) || entry.FullName.EndsWith("\\", StringComparison.Ordinal))
                    throw new InvalidDataException("Directory entries are not allowed in the payload archive.");
                if (IsZipSymlinkOrReparse(entry)) throw new InvalidDataException("Links are not allowed in the payload archive: " + name);
                if (names.ContainsKey(name)) throw new InvalidDataException("Duplicate archive path: " + name);
                names.Add(name, entry);
            }
            foreach (PackageFile file in manifest.Files)
                if (!names.ContainsKey(file.Path)) throw new InvalidDataException("Manifest file is missing from archive: " + file.Path);
        }

        private static void ValidateOwnedPathSet(IEnumerable<string> paths)
        {
            HashSet<string> set = new HashSet<string>(paths, StringComparer.OrdinalIgnoreCase);
            foreach (string path in set)
            {
                string[] parts = path.Split('/');
                string prefix = "";
                for (int i = 0; i < parts.Length - 1; i++)
                {
                    prefix = prefix.Length == 0 ? parts[i] : prefix + "/" + parts[i];
                    if (set.Contains(prefix)) throw new InvalidDataException("Prior owner marker has a file/directory conflict: " + prefix + " / " + path);
                }
            }
        }

        private static void VerifyEntryContent(List<ZipArchiveEntry> entries, PackageManifest manifest)
        {
            Dictionary<string, PackageFile> expected = manifest.Files.ToDictionary(f => f.Path, StringComparer.OrdinalIgnoreCase);
            foreach (ZipArchiveEntry entry in entries)
            {
                PackageFile file = expected[NormalizeArchivePath(entry.FullName)];
                if (entry.Length != file.Size) throw new InvalidDataException("Payload size mismatch: " + file.Path);
                using (Stream input = entry.Open())
                using (SHA256 algorithm = SHA256.Create())
                {
                    string hash = ToHex(algorithm.ComputeHash(input));
                    if (!FixedTimeHexEquals(file.Sha256, hash)) throw new InvalidDataException("Payload file hash mismatch: " + file.Path);
                }
            }
        }

        internal static void EnsureStageMatchesManifest(string stage, PackageManifest manifest)
        {
            if (!Directory.Exists(stage)) throw new DirectoryNotFoundException("Verified staging directory is missing.");
            EnsureNoReparsePointsInExistingPath(stage);
            HashSet<string> expected = new HashSet<string>(manifest.Files.Select(f => f.Path), StringComparer.OrdinalIgnoreCase);
            foreach (PackageFile file in manifest.Files)
            {
                string path = ResolveBeneath(stage, file.Path);
                EnsureNoReparsePointsInExistingPath(path);
                if (!File.Exists(path) || new FileInfo(path).Length != file.Size || !FixedTimeHexEquals(file.Sha256, Sha256File(path)))
                    throw new InvalidDataException("Staging file does not match manifest: " + file.Path);
            }
            VerifyTreeHasNoUnlistedEntries(stage, stage, expected);
        }

        private static void PreflightTarget(string target, List<PackageFile> files, Dictionary<string, OwnedFile> oldFiles)
        {
            foreach (PackageFile item in files)
            {
                string destination = ResolveBeneath(target, item.Path);
                string parent = Path.GetDirectoryName(destination);
                EnsureNoReparsePointsInExistingPath(parent);
                string current = target;
                string[] parts = item.Path.Split('/');
                for (int i = 0; i < parts.Length - 1; i++)
                {
                    current = Path.Combine(current, parts[i]);
                    if (File.Exists(current)) throw new IOException("A package directory conflicts with an existing file: " + current);
                    if (Directory.Exists(current)) EnsureNoReparsePointsInExistingPath(current);
                }
                if (Directory.Exists(destination)) throw new IOException("A package file conflicts with an existing directory: " + destination);
                if (File.Exists(destination) && !oldFiles.ContainsKey(item.Path))
                    throw new IOException("An unowned file already exists at the package destination: " + destination);
            }
        }

        private static List<string> Rollback(string target, string markerPath, byte[] oldMarkerBytes,
            byte[] newMarkerBytes, bool markerCommitted, HashSet<string> changedPaths, List<PackageFile> newFiles,
            Dictionary<string, OwnedFile> oldFiles, Dictionary<string, string> backups,
            Dictionary<string, string> originalHashes, List<string> createdDirectories, bool targetCreated, ExecutableGate executableGate)
        {
            List<string> errors = new List<string>();
            Dictionary<string, PackageFile> desired = newFiles.ToDictionary(f => f.Path, StringComparer.OrdinalIgnoreCase);
            foreach (string relative in changedPaths.Reverse())
            {
                try
                {
                    string destination = ResolveBeneath(target, relative);
                    bool wasOwned = oldFiles.ContainsKey(relative) && backups.ContainsKey(relative);
                    if (wasOwned)
                    {
                        string oldHash = originalHashes[relative];
                        string currentHash = File.Exists(destination) ? executableGate.Hash(destination) : null;
                        if (currentHash == oldHash) continue;
                        if (currentHash != null && desired.ContainsKey(relative) && !FixedTimeHexEquals(desired[relative].Sha256, currentHash))
                            throw new IOException("Refusing to overwrite a changed file during rollback: " + relative);
                        string temp = destination + ".fm-rollback-" + Guid.NewGuid().ToString("N") + ".tmp";
                        File.Copy(backups[relative], temp, false);
                        if (ExecutableGate.IsExecutable(destination)) executableGate.Publish(temp, destination, oldHash);
                        else if (File.Exists(destination)) File.Replace(temp, destination, null, true);
                        else File.Move(temp, destination);
                    }
                    else if (File.Exists(destination))
                    {
                        if (!desired.ContainsKey(relative) || !FixedTimeHexEquals(desired[relative].Sha256, executableGate.Hash(destination)))
                            throw new IOException("Refusing to delete a changed file during rollback: " + relative);
                        if (ExecutableGate.IsExecutable(destination)) executableGate.Remove(destination); else File.Delete(destination);
                    }
                }
                catch (Exception ex) { errors.Add(ex.Message); }
            }

            try
            {
                if (oldMarkerBytes == null)
                {
                    if (File.Exists(markerPath) && newMarkerBytes != null && FixedTimeHexEquals(Sha256(newMarkerBytes), Sha256File(markerPath)))
                        File.Delete(markerPath);
                }
                else if (File.Exists(markerPath))
                {
                    string currentHash = Sha256File(markerPath);
                    if (newMarkerBytes == null || FixedTimeHexEquals(Sha256(newMarkerBytes), currentHash))
                    {
                        string temp = markerPath + ".fm-rollback-" + Guid.NewGuid().ToString("N") + ".tmp";
                        File.WriteAllBytes(temp, oldMarkerBytes);
                        File.Replace(temp, markerPath, null, true);
                    }
                }
                else if (oldMarkerBytes != null)
                {
                    File.WriteAllBytes(markerPath, oldMarkerBytes);
                }
            }
            catch (Exception ex) { errors.Add("owner marker: " + ex.Message); }

            try { CleanupEmptyDirectories(createdDirectories); }
            catch (Exception ex) { errors.Add("created directories: " + ex.Message); }
            if (targetCreated)
            {
                try { if (Directory.Exists(target) && !Directory.EnumerateFileSystemEntries(target).Any()) Directory.Delete(target, false); }
                catch (Exception ex) { errors.Add("new install folder: " + ex.Message); }
            }
            return errors;
        }

        internal static string UnownedDirectoryMessage(string target)
        {
            return "无法更新：所选文件夹非空，但缺少安装归属标记。\r\n所选路径：" + target +
                "\r\n缺失标记：" + Path.Combine(target, MarkerFileName) +
                "\r\n请确认是否选中了程序实际所在的子目录；可选择带有效安装标记的原安装目录，或另选全新空目录。" +
                "\r\n若这是旧版或便携版，请先提供只读诊断报告以确认版本。不要删除配置、手工补标记或覆盖未知文件。";
        }

        // Registry entries are hints only. Inspect a marker and its owned files
        // before offering an existing directory for a same-channel update.
        internal static OwnerMarker InspectOwnedInstallation(string targetDirectory, string productId, string expectedProfile)
        {
            string target = NormalizeFullPath(targetDirectory);
            EnsureNoReparsePointsInExistingPath(target);
            string path = Path.Combine(target, MarkerFileName);
            if (!File.Exists(path)) throw new IOException(UnownedDirectoryMessage(target));
            EnsureNoReparsePointsInExistingPath(path);
            if (new FileInfo(path).Length > 262144) throw new InvalidDataException("安装归属标记过大：" + path);
            OwnerMarker marker = DeserializeOwner(File.ReadAllBytes(path));
            if (marker == null || !Path.IsPathRooted(marker.InstallRoot) || !Path.IsPathRooted(marker.ProfileRoot))
                throw new InvalidDataException("安装归属标记必须包含完整的程序和配置路径：" + path);
            ValidateOwnerMarker(marker, target, productId);
            if (!String.Equals(NormalizeFullPath(marker.ProfileRoot), NormalizeFullPath(expectedProfile), StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("原安装的配置路径与本通道不匹配，不能更新或混合配置：" + marker.ProfileRoot);
            EnsureNoReparsePointsInExistingPath(marker.ProfileRoot);
            HashSet<string> paths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (OwnedFile file in marker.Files)
            {
                ValidateRelativeFilePath(file.Path);
                RequireSha256(file.Sha256, "owner marker file SHA-256");
                if (!paths.Add(file.Path)) throw new InvalidDataException("安装归属标记包含重复路径。");
                string owned = ResolveBeneath(target, file.Path);
                EnsureNoReparsePointsInExistingPath(owned);
                if (File.Exists(owned) && !FixedTimeHexEquals(file.Sha256, Sha256File(owned)))
                    throw new IOException("原安装文件已被修改，停止更新以保护文件：" + owned);
            }
            ValidateOwnedPathSet(paths);
            if ((!paths.Contains("filesmate_rust.exe") && !paths.Contains("filesmate-rust.exe")) || String.IsNullOrWhiteSpace(marker.Version))
                throw new InvalidDataException("安装标记缺少主程序或版本，需先提供只读诊断报告。");
            return marker;
        }

        private static void ValidateOwnerMarker(OwnerMarker marker, string target, string productId)
        {
            if (marker == null || marker.Schema != 2 || marker.ProductId != productId ||
                !String.Equals(NormalizeFullPath(marker.InstallRoot), target, StringComparison.OrdinalIgnoreCase) ||
                String.IsNullOrWhiteSpace(marker.ProfileRoot) || marker.Files == null)
                throw new InvalidDataException("安装归属标记的产品或安装路径与当前更新包不匹配。\r\n所选路径：" + target +
                    "\r\n本包产品：" + productId + "\r\n请使用原通道的更新包并选择原安装目录；不要手工修改标记或混合配置。");
            RequireSha256(marker.ManifestSha256, "previous manifest SHA-256");
            if (marker.Files.Count > MaxFileCount) throw new InvalidDataException("Previous owner marker contains too many files.");
        }

        private static OwnerMarker DeserializeOwner(byte[] bytes)
        {
            try { return (OwnerMarker)Deserialize(typeof(OwnerMarker), bytes); }
            catch (Exception ex) { throw new InvalidDataException("The existing owner marker is invalid.", ex); }
        }

        private static PackageManifest DeserializeManifest(byte[] bytes)
        {
            try { return (PackageManifest)Deserialize(typeof(PackageManifest), bytes); }
            catch (Exception ex) { throw new InvalidDataException("Package manifest is invalid.", ex); }
        }

        private static object Deserialize(Type type, byte[] bytes)
        {
            DataContractJsonSerializer serializer = new DataContractJsonSerializer(type);
            using (MemoryStream stream = new MemoryStream(bytes, false)) return serializer.ReadObject(stream);
        }

        private static byte[] Serialize(object value)
        {
            DataContractJsonSerializer serializer = new DataContractJsonSerializer(value.GetType());
            using (MemoryStream stream = new MemoryStream())
            {
                serializer.WriteObject(stream, value);
                return stream.ToArray();
            }
        }

        private static string NormalizeArchivePath(string path)
        {
            if (path == null) throw new InvalidDataException("Null archive path.");
            if (path.IndexOf('\\') >= 0) throw new InvalidDataException("Backslashes are not allowed in ZIP member names.");
            return path;
        }

        private static bool IsZipSymlinkOrReparse(ZipArchiveEntry entry)
        {
            int unixType = (entry.ExternalAttributes >> 16) & 0xF000;
            return unixType == 0xA000 || (entry.ExternalAttributes & (int)FileAttributes.ReparsePoint) != 0;
        }

        private static void VerifyTreeHasNoUnlistedEntries(string root, string directory, HashSet<string> expected)
        {
            foreach (string child in Directory.GetFileSystemEntries(directory))
            {
                FileAttributes attributes = File.GetAttributes(child);
                if ((attributes & FileAttributes.ReparsePoint) != 0)
                    throw new IOException("Reparse point in staged payload: " + child);
                if ((attributes & FileAttributes.Directory) != 0)
                {
                    VerifyTreeHasNoUnlistedEntries(root, child, expected);
                    continue;
                }
                string relative = child.Substring(root.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar).Length + 1)
                    .Replace(Path.DirectorySeparatorChar, '/').Replace(Path.AltDirectorySeparatorChar, '/');
                if (!expected.Contains(relative)) throw new InvalidDataException("Unlisted file exists in verified staging directory: " + relative);
            }
        }

        private static string ResolveBeneath(string root, string relative)
        {
            ValidateRelativeFilePath(relative);
            string fullRoot = NormalizeFullPath(root);
            string destination = Path.GetFullPath(Path.Combine(fullRoot, relative.Replace('/', Path.DirectorySeparatorChar)));
            string prefix = fullRoot.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar) + Path.DirectorySeparatorChar;
            if (!destination.StartsWith(prefix, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("Package path escapes its root: " + relative);
            return destination;
        }

        private static void EnsureDirectoryChain(string root, string directory, List<string> created)
        {
            string fullRoot = NormalizeFullPath(root);
            string fullDirectory = NormalizeFullPath(directory);
            if (!IsSameOrChild(fullDirectory, fullRoot)) throw new InvalidDataException("Directory escapes install root.");
            if (!Directory.Exists(fullRoot))
            {
                Directory.CreateDirectory(fullRoot);
                if (created != null) created.Add(fullRoot);
            }
            string relative = fullDirectory.Length == fullRoot.Length ? "" : fullDirectory.Substring(fullRoot.Length).TrimStart(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
            string current = fullRoot;
            foreach (string part in relative.Split(new char[] { Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar }, StringSplitOptions.RemoveEmptyEntries))
            {
                current = Path.Combine(current, part);
                if (File.Exists(current)) throw new IOException("A directory component is an existing file: " + current);
                if (!Directory.Exists(current))
                {
                    Directory.CreateDirectory(current);
                    if (created != null) created.Add(current);
                }
                EnsureNoReparsePointsInExistingPath(current);
            }
        }

        private static void CleanupEmptyDirectories(List<string> directories)
        {
            foreach (string directory in directories.AsEnumerable().Reverse())
                if (Directory.Exists(directory) && !Directory.EnumerateFileSystemEntries(directory).Any())
                    Directory.Delete(directory, false);
        }

        private static void DeleteOwnedTree(string path)
        {
            if (String.IsNullOrEmpty(path) || (!Directory.Exists(path) && !File.Exists(path))) return;
            string full = NormalizeFullPath(path);
            if (IsVolumeRoot(full)) throw new IOException("Refusing to delete a volume root.");
            FileAttributes rootAttributes = File.GetAttributes(full);
            if ((rootAttributes & FileAttributes.ReparsePoint) != 0)
            {
                if ((rootAttributes & FileAttributes.Directory) != 0) Directory.Delete(full, false);
                else File.Delete(full);
                return;
            }
            if ((rootAttributes & FileAttributes.Directory) == 0)
            {
                File.Delete(full);
                return;
            }
            foreach (string child in Directory.GetFileSystemEntries(full)) DeleteOwnedTree(child);
            Directory.Delete(full, false);
        }

        private static void CopyBounded(Stream input, Stream output, long maximum)
        {
            byte[] buffer = new byte[65536];
            long total = 0;
            int read;
            while ((read = input.Read(buffer, 0, buffer.Length)) != 0)
            {
                total += read;
                if (total > maximum) throw new InvalidDataException("File exceeded its declared size.");
                output.Write(buffer, 0, read);
            }
            if (total != maximum) throw new InvalidDataException("File size does not match its manifest.");
        }

        private static string NormalizeFullPath(string path)
        {
            if (String.IsNullOrWhiteSpace(path)) throw new InvalidDataException("A required path is empty.");
            string full = Path.GetFullPath(path);
            string root = Path.GetPathRoot(full);
            return full.Length > root.Length ? full.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar) : full;
        }

        private static bool IsVolumeRoot(string fullPath)
        {
            string full = NormalizeFullPath(fullPath);
            return String.Equals(full, Path.GetPathRoot(full), StringComparison.OrdinalIgnoreCase);
        }

        private static void RejectProtectedInstallRoot(string target)
        {
            string windows = Environment.GetFolderPath(Environment.SpecialFolder.Windows);
            string programFiles = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
            string programFilesX86 = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFilesX86);
            foreach (string protectedPath in new string[] { windows, programFiles, programFilesX86 })
            {
                if (String.IsNullOrWhiteSpace(protectedPath)) continue;
                string root = NormalizeFullPath(protectedPath);
                if (IsSameOrChild(target, root))
                    throw new InvalidDataException("Choose a user-writable install folder outside Windows and Program Files.");
            }
        }

        private static bool IsSameOrChild(string candidate, string root)
        {
            string c = NormalizeFullPath(candidate);
            string r = NormalizeFullPath(root);
            return String.Equals(c, r, StringComparison.OrdinalIgnoreCase) ||
                c.StartsWith(r.TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar) + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase);
        }

        private static void RequireSha256(string value, string label)
        {
            if (value == null || value.Length != 64) throw new InvalidDataException("Invalid " + label + ".");
            for (int i = 0; i < value.Length; i++)
                if (!Uri.IsHexDigit(value[i])) throw new InvalidDataException("Invalid " + label + ".");
        }

        private static bool FixedTimeHexEquals(string left, string right)
        {
            if (left == null || right == null || left.Length != right.Length) return false;
            int mismatch = 0;
            for (int i = 0; i < left.Length; i++) mismatch |= Char.ToLowerInvariant(left[i]) ^ Char.ToLowerInvariant(right[i]);
            return mismatch == 0;
        }

        private static string ToHex(byte[] bytes)
        {
            StringBuilder result = new StringBuilder(bytes.Length * 2);
            foreach (byte value in bytes) result.Append(value.ToString("x2"));
            return result.ToString();
        }

        private static bool IsNumberedDevice(string value, string prefix)
        {
            if (!value.StartsWith(prefix, StringComparison.Ordinal) || value.Length != prefix.Length + 1) return false;
            char digit = value[value.Length - 1];
            return digit >= '1' && digit <= '9';
        }
    }
}
