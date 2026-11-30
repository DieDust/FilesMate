#if NATIVE_FILENAME_INDEX
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Numerics;
using System.Runtime.InteropServices;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Security;
using System.Security.AccessControl;
using System.Security.Principal;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.Win32.SafeHandles;

namespace FilesMate.Setup
{
    // Retire only the old engine's cache payloads inside a previously bound private output.
    // Imported source selectors, user-selected parent folders and the proof files are retained.
    internal static class LegacySnapshotRetirement
    {
        private const string ReceiptPrefix = "index-output-container-";
        private const uint ReadAttributes = 0x80;
        private const uint GenericRead = 0x80000000;
        private const uint DeleteAccess = 0x10000;
        private const ulong SnapshotMagic = 0x0000005844494C53;
        private const uint DeltaMagic = 0x31444D46;

        private const string Generation = "[0-9a-f]{32}";
        private static readonly Regex CacheName = new Regex(
            @"\A(?:" + Generation + @"\.(?:idx(?:\.tmp)?|delta)|retired-" + Generation + @"\.idx)\z",
            RegexOptions.CultureInvariant);
        private static readonly Regex SupportName = new Regex(
            @"\A(?:" + Generation + @"\.(?:idx\.source\.json|delta\.(?:source|provenance)\.json|compound\.pending|write-proof)" +
            "|retired-" + Generation + @"\.idx\.source\.json" +
            "|ownership-" + Generation + "(?:-" + Generation + @")?\.json" +
            "|(?:ownership-pending|ownership-archive|inflight-pending|snapshot-budget-pending)-" + Generation + @"\.json" +
            "|commit-" + Generation + @"\.pending" +
            "|retirement-" + Generation + @"(?:\.intent|\.outcome|-recovery-" + Generation + @")?\.json" +
            @"|snapshot-budget-reservation-[0-9]+\.json)\z",
            RegexOptions.CultureInvariant);
        private static readonly HashSet<string> SupportFiles = new HashSet<string>(StringComparer.Ordinal) {
            "OUTPUT-NONCE", "current.source.json", "current.compound.source.json", "inflight-ledger.json",
            "ownership-ledger.json", "snapshot-write-budget.json", "snapshot-write-policy.json",
            "writer.lock", "session-writer.lock", "index-storage.lock"
        };

        [DataContract]
        private sealed class OutputIdentity
        {
            [DataMember(Name = "path", IsRequired = true)] public string Path { get; set; }
            [DataMember(Name = "serial64", IsRequired = true)] public ulong Serial { get; set; }
            [DataMember(Name = "id", IsRequired = true)] public string Id { get; set; }
        }

        [DataContract]
        private sealed class ContainerReceipt
        {
            [DataMember(Name = "storage", IsRequired = true)] public OutputIdentity Storage { get; set; }
            [DataMember(Name = "parent", IsRequired = true)] public OutputIdentity Container { get; set; }
            [DataMember(Name = "nonce", IsRequired = true)] public string Nonce { get; set; }
        }

        internal static void Retire(string profileRoot, string fixtureRoot)
        {
            try
            {
                string settings = Path.Combine(profileRoot, "settings-v1");
                if (!Directory.Exists(settings)) return;
                using (var pins = new DirectoryPins(settings))
                using (var identity = WindowsIdentity.GetCurrent())
                {
                    foreach (string receipt in Directory.EnumerateFiles(settings, ReceiptPrefix + "*.json"))
                    {
                        try { RetireContainer(receipt, identity.User, fixtureRoot); }
                        catch (Exception error)
                        {
                            if (!ExpectedFailure(error)) throw;
                            Trace.TraceWarning("Legacy index output was retained: {0}", error.GetType().Name);
                        }
                    }
                }
            }
            catch (Exception error)
            { Trace.TraceWarning("Legacy index retirement was skipped: {0}", error.GetType().Name); }
        }

        private static bool ExpectedFailure(Exception error)
        {
            return error is IOException || error is InvalidDataException || error is UnauthorizedAccessException || error is SecurityException ||
                error is ArgumentException || error is SerializationException || error is Win32Exception;
        }

        private static void RetireContainer(string receiptPath, SecurityIdentifier owner, string fixtureRoot)
        {
            using (var input = new FileStream(OpenFile(receiptPath, false, GenericRead), FileAccess.Read))
            {
                if (input.Length > 16384) throw new InvalidDataException();
                var serializer = new DataContractJsonSerializer(typeof(ContainerReceipt));
                var receipt = (ContainerReceipt)serializer.ReadObject(input);
                if (receipt == null || receipt.Storage == null || receipt.Container == null || !IsNonce(receipt.Nonce))
                    throw new InvalidDataException();
                string storage = LocalCanonicalPath(receipt.Storage.Path);
                string container = LocalCanonicalPath(receipt.Container.Path);
                if (!SamePath(Path.GetDirectoryName(container), storage) || !IsNonce(Path.GetFileName(container)))
                    throw new InvalidDataException();
                if (fixtureRoot != null && !container.StartsWith(fixtureRoot.TrimEnd('\\') + "\\", StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException();
                if (receipt.Storage.Id == null || !Regex.IsMatch(receipt.Storage.Id, @"^[0-9]{1,39}$"))
                    throw new InvalidDataException();
                string binding = "[" + receipt.Storage.Serial.ToString(CultureInfo.InvariantCulture) + ",\"" + receipt.Storage.Id + "\"]";
                string expectedName = ReceiptPrefix + SetupCore.Sha256(Encoding.UTF8.GetBytes(binding)) + ".json";
                if (!String.Equals(Path.GetFileName(receiptPath), expectedName, StringComparison.Ordinal))
                    throw new InvalidDataException();

                using (var pins = new DirectoryPins(container))
                {
                    MatchIdentity(pins.Parent, receipt.Storage);
                    MatchIdentity(pins.Leaf, receipt.Container);
                    RequirePrivateDirectory(container, owner);
                    if (ReadNonce(container, "OUTPUT-NONCE") != receipt.Nonce ||
                        ReadNonce(container, "INDEX-CONTAINER-V1") != receipt.Nonce) throw new InvalidDataException();
                    foreach (string source in Directory.EnumerateDirectories(container).Where(p => IsNonce(Path.GetFileName(p))))
                    {
                        try { RetireSource(source, owner); }
                        catch (Exception error)
                        {
                            if (!ExpectedFailure(error)) throw;
                            Trace.TraceWarning("Legacy index source was retained: {0}", error.GetType().Name);
                        }
                    }
                }
            }
        }

        private static void RetireSource(string directory, SecurityIdentifier owner)
        {
            using (OpenFile(directory, true, ReadAttributes))
            {
                RequirePrivateDirectory(directory, owner);
                if (!IsNonce(ReadNonce(directory, "OUTPUT-NONCE"))) throw new InvalidDataException();

                // Preflight every leaf before touching a cache. Held handles reject concurrent
                // writers or replacements and name-based deletion is never used.
                var pinned = new List<FileStream>();
                var caches = new List<FileStream>();
                try
                {
                    foreach (string path in Directory.EnumerateFileSystemEntries(directory))
                    {
                        string name = Path.GetFileName(path);
                        bool cache = CacheName.IsMatch(name);
                        if (!cache && !SupportFiles.Contains(name) && !SupportName.IsMatch(name))
                            throw new InvalidDataException();
                        var file = new FileStream(OpenFile(path, false, GenericRead | (cache ? DeleteAccess : 0u)), FileAccess.Read);
                        pinned.Add(file);
                        if (!cache) continue;
                        RequirePrivateAccess(File.GetAccessControl(path, AccessControlSections.Access | AccessControlSections.Owner), owner);
                        using (var reader = new BinaryReader(file, Encoding.UTF8, true))
                        {
                            bool valid = name.EndsWith(".delta", StringComparison.Ordinal)
                                ? reader.ReadUInt32() == DeltaMagic : reader.ReadUInt64() == SnapshotMagic;
                            if (!valid) throw new InvalidDataException();
                        }
                        caches.Add(file);
                    }
                    foreach (FileStream cache in caches)
                    {
                        byte remove = 1;
                        if (!SetFileInformationByHandle(cache.SafeFileHandle, 4, ref remove, 1))
                            throw new Win32Exception(Marshal.GetLastWin32Error());
                    }
                }
                finally { foreach (FileStream file in pinned) file.Dispose(); }
            }
        }

        private static void RequirePrivateDirectory(string path, SecurityIdentifier owner)
        {
            var security = Directory.GetAccessControl(path, AccessControlSections.Access | AccessControlSections.Owner);
            if (!security.AreAccessRulesProtected) throw new InvalidDataException();
            RequirePrivateAccess(security, owner);
        }

        private static void RequirePrivateAccess(FileSystemSecurity security, SecurityIdentifier owner)
        {
            var descriptor = new RawSecurityDescriptor(security.GetSecurityDescriptorBinaryForm(), 0);
            if (owner == null || descriptor.Owner != owner || descriptor.DiscretionaryAcl == null) throw new InvalidDataException();
            foreach (GenericAce entry in descriptor.DiscretionaryAcl)
            {
                var rule = entry as CommonAce;
                if (rule == null || rule.IsCallback) throw new InvalidDataException();
                if (rule.AceQualifier != AceQualifier.AccessAllowed) continue;
                string sid = rule.SecurityIdentifier.Value;
                if (sid != owner.Value && sid != "S-1-5-18" && sid != "S-1-5-32-544" && sid != "S-1-3-0")
                    throw new InvalidDataException();
            }
        }

        private static string ReadNonce(string directory, string name)
        {
            using (var file = new FileStream(OpenFile(Path.Combine(directory, name), false, GenericRead), FileAccess.Read))
            using (var reader = new BinaryReader(file))
            {
                if (file.Length != 32) throw new InvalidDataException();
                return Encoding.ASCII.GetString(reader.ReadBytes(32));
            }
        }

        private static bool IsNonce(string value)
        {
            Guid parsed;
            return Guid.TryParseExact(value, "N", out parsed) && parsed != Guid.Empty && parsed.ToString("N") == value;
        }

        private static string LocalCanonicalPath(string path)
        {
            if (path == null || !Regex.IsMatch(path, @"^[a-zA-Z]:\\") || path.IndexOf(':', 2) >= 0 ||
                !String.Equals(Path.GetFullPath(path), path, StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException();
            return path;
        }

        private static bool SamePath(string left, string right)
        {
            return left != null && right != null && String.Equals(left.TrimEnd('\\'), right.TrimEnd('\\'), StringComparison.OrdinalIgnoreCase);
        }

        private static void MatchIdentity(SafeFileHandle handle, OutputIdentity expected)
        {
            FileIdInfo info;
            if (!GetFileInformationByHandleEx(handle, 18, out info, (uint)Marshal.SizeOf(typeof(FileIdInfo))))
                throw new Win32Exception(Marshal.GetLastWin32Error());
            var positive = new byte[17];
            Buffer.BlockCopy(info.Id, 0, positive, 0, 16);
            if (info.Serial != expected.Serial || new BigInteger(positive).ToString(CultureInfo.InvariantCulture) != expected.Id)
                throw new InvalidDataException();
        }

        private sealed class DirectoryPins : IDisposable
        {
            private readonly List<SafeFileHandle> handles = new List<SafeFileHandle>();
            internal SafeFileHandle Leaf { get { return handles[handles.Count - 1]; } }
            internal SafeFileHandle Parent { get { return handles[handles.Count - 2]; } }

            internal DirectoryPins(string path)
            {
                var chain = new Stack<string>();
                for (var dir = new DirectoryInfo(path); dir != null; dir = dir.Parent) chain.Push(dir.FullName);
                try { foreach (string part in chain) handles.Add(OpenFile(part, true, ReadAttributes)); }
                catch { Dispose(); throw; }
            }

            public void Dispose()
            {
                for (int i = handles.Count - 1; i >= 0; i--) handles[i].Dispose();
            }
        }

        private static SafeFileHandle OpenFile(string path, bool directory, uint access)
        {
            // FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS, without share-delete.
            SafeFileHandle file = CreateFile(path, access, directory ? 3u : 1u, IntPtr.Zero, 3, 0x02200000, IntPtr.Zero);
            if (file.IsInvalid)
            {
                int error = Marshal.GetLastWin32Error();
                file.Dispose();
                throw new Win32Exception(error);
            }
            try
            {
                FileInformation info;
                if (GetFileType(file) != 1 || !GetFileInformationByHandle(file, out info) ||
                    ((info.Attributes & 0x10) != 0) != directory || (info.Attributes & 0x400) != 0 ||
                    (!directory && info.Links != 1)) throw new InvalidDataException();
                return file;
            }
            catch { file.Dispose(); throw; }
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct FileInformation
        {
            internal uint Attributes;
            internal System.Runtime.InteropServices.ComTypes.FILETIME Creation, Access, Write;
            internal uint Serial, LengthHigh, LengthLow, Links, NumberHigh, NumberLow;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct FileIdInfo
        {
            internal ulong Serial;
            [MarshalAs(UnmanagedType.ByValArray, SizeConst = 16)] internal byte[] Id;
        }

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern SafeFileHandle CreateFile(string path, uint access, uint share, IntPtr security,
            uint creation, uint flags, IntPtr template);
        [DllImport("kernel32.dll")]
        private static extern uint GetFileType(SafeFileHandle file);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool GetFileInformationByHandle(SafeFileHandle file, out FileInformation info);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool GetFileInformationByHandleEx(SafeFileHandle file, int type, out FileIdInfo info, uint size);
        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool SetFileInformationByHandle(SafeFileHandle file, int type, ref byte info, uint size);
    }
}
#endif
