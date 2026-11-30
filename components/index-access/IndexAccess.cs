using System;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.AccessControl;
using System.Security.Cryptography;
using System.Security.Principal;
using System.Text;

namespace FilesMate.IndexAccess
{
    // First-use approval and ordinary access to a fixed, demand-only Task Scheduler action.
    internal static class Program
    {
        private const string BundleName = "FilesMate Index Access v3";
        private const string NativeName = "FilesMate.IndexTask.exe";
        private const string HostName = "FilesMate.Lertaro.LiveHost.exe";
        private const string BundleStamp = "bundle-inventory.sha256";
        private const int BundleRefreshRequired = 0x00F177;
        private const string TaskArguments = "--scheduled-bootstrap $(Arg0) $(Arg1) $(Arg2) $(Arg3) $(Arg4) $(Arg5) $(Arg6)";
        private const int InteractiveToken = 3;
        private const int Highest = 1;
        private const int CreateOnly = 2;
        private const int DoNotAddPrincipal = 0x10;
        private const int ReadAndExecute = 0x1200A9;
        private const uint FileReadExecute = 0xA01200A9;
        private const int TaskNotFound = unchecked((int)0x80070002);
        private static readonly Guid TaskSchedulerClass = new Guid("0f87369f-a4e5-4cfc-bd3e-73e6154572dd");
        private static readonly SecurityIdentifier SystemSid = new SecurityIdentifier(WellKnownSidType.LocalSystemSid, null);
        private static readonly SecurityIdentifier AdminSid = new SecurityIdentifier(WellKnownSidType.BuiltinAdministratorsSid, null);

        private static string AppRoot { get { return Path.GetDirectoryName(Assembly.GetExecutingAssembly().Location); } }
        private static string ProtectedRoot { get { return Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles), BundleName); } }

        // The elevated native launcher forwards this exit code to the desktop.
        private enum Stage { Caller = 1, Privilege, Scheduler, Bundle, Register, Verify, Revoke, Launch }

        private static int Failure(Stage stage, int code) { return ((int)stage << 24) | (code & 0x00FFFFFF); }

        [STAThread]
        private static int Main(string[] args)
        {
            Stage stage = Stage.Caller;
            try
            {
                using (var account = WindowsIdentity.GetCurrent())
                {
                    var caller = RequireCaller(args, account);
                    string name = "FilesMate-IndexAccess-v3-" + account.User.Value;
                    bool configure = args.Length == 3 && (args[0] == "grant" || args[0] == "refresh" || args[0] == "revoke");
                    if (configure && !new WindowsPrincipal(account).IsInRole(WindowsBuiltInRole.Administrator))
                        return Failure(Stage.Privilege, 5);
                    stage = Stage.Scheduler;
                    Type schedulerType = Type.GetTypeFromCLSID(TaskSchedulerClass, true);
                    dynamic scheduler = Activator.CreateInstance(schedulerType);
                    scheduler.Connect();
                    dynamic root = scheduler.GetFolder("\\");
                    if (args[0] == "grant" && args.Length == 3)
                    {
                        stage = Stage.Bundle;
                        PrepareProtectedBundle();
                        stage = Stage.Register;
                        EnsureTask((object)root, name,
                            () => Register((object)scheduler, (object)root, name, account.User),
                            task => { stage = Stage.Verify; VerifyTask((dynamic)task, account.User); });
                        return 0;
                    }
                    if (args[0] == "refresh" && args.Length == 3)
                    {
                        stage = Stage.Verify;
                        dynamic existing = root.GetTask(name);
                        VerifyTaskRegistration(existing, account.User);
                        stage = Stage.Bundle;
                        PrepareProtectedBundle();
                        return 0;
                    }
                    if (args[0] == "revoke" && args.Length == 3)
                    {
                        stage = Stage.Verify;
                        object task = FindTask((object)root, name);
                        if (task != null)
                        {
                            VerifyTaskRegistration((dynamic)task, account.User);
                            stage = Stage.Revoke;
                            root.DeleteTask(name, 0);
                        }
                        return 0;
                    }
                    if (args[0] == "status" && args.Length == 3)
                    {
                        stage = Stage.Verify;
                        VerifyTaskRegistration(root.GetTask(name), account.User);
                        stage = Stage.Bundle;
                        return BundleNeedsRefresh(ProtectedRoot) ? Failure(Stage.Bundle, BundleRefreshRequired) : 0;
                    }
                    if (args[0] == "launch" && args.Length == 8 && ValidBootstrap(args))
                    {
                        stage = Stage.Verify;
                        dynamic task = root.GetTask(name);
                        VerifyTask(task, account.User);
                        string[] fields = args.Skip(1).ToArray();
                        // Preserve the parent's exact creation identity through the scheduler handoff.
                        if (caller != ulong.Parse(fields[1], CultureInfo.InvariantCulture)) return 1;
                        stage = Stage.Launch;
                        try { task.Run((object)fields); }
                        catch (COMException) { return 2; }
                        byte[] path = Encoding.UTF8.GetBytes(Path.Combine(ProtectedRoot, HostName));
                        using (var output = Console.OpenStandardOutput()) output.Write(path, 0, path.Length);
                        return 0;
                    }
                }
            }
            catch (Exception error)
            {
                Console.Error.WriteLine(stage + " " + error.GetType().Name + " " + error.HResult.ToString("X8"));
                return Failure(stage, error.HResult);
            }
            return 1;
        }

        private static ulong RequireCaller(string[] args, WindowsIdentity account)
        {
            int pid;
            ulong expected;
            if (args.Length < 3 || !int.TryParse(args[1], NumberStyles.None, CultureInfo.InvariantCulture, out pid) || pid <= 0 ||
                !ulong.TryParse(args[2], NumberStyles.None, CultureInfo.InvariantCulture, out expected) || expected == 0)
                throw new InvalidDataException("Invalid caller binding");
            using (var caller = Process.GetProcessById(pid))
            {
                string expectedImage = Path.Combine(AppRoot, "filesmate-rust.exe");
                if (caller.HasExited || !SamePath(caller.MainModule.FileName, expectedImage) ||
                    (ulong)caller.StartTime.ToFileTimeUtc() != expected)
                    throw new UnauthorizedAccessException("Caller image or generation changed");
                IntPtr token;
                if (!OpenProcessToken(caller.Handle, 8, out token)) throw new UnauthorizedAccessException();
                try
                {
                    using (var identity = new WindowsIdentity(token))
                        if (identity.User != account.User) throw new UnauthorizedAccessException("A different user approved the request");
                }
                finally { CloseHandle(token); }
            }
            return expected;
        }

        private static bool ValidBootstrap(string[] args)
        {
            var nonces = args.Skip(3).Take(4).ToArray();
            ulong incarnation;
            return nonces.All(s => s.Length == 32 && s.All(Uri.IsHexDigit) && s.Any(c => c != '0')) &&
                nonces.Distinct(StringComparer.OrdinalIgnoreCase).Count() == 4 &&
                ulong.TryParse(args[7], NumberStyles.None, CultureInfo.InvariantCulture, out incarnation) && incarnation > 0;
        }

        private static bool SamePath(string a, string b) { return String.Equals(Path.GetFullPath(a), Path.GetFullPath(b), StringComparison.OrdinalIgnoreCase); }
        private static bool TrustedWriter(SecurityIdentifier sid) { return sid == SystemSid || sid == AdminSid; }

        internal static object FindTask(object folder, string name)
        {
            try { return ((dynamic)folder).GetTask(name); }
            catch (Exception error)
            {
                // COM interop may translate ERROR_FILE_NOT_FOUND into FileNotFoundException.
                if (error.HResult == TaskNotFound) return null;
                throw;
            }
        }

        internal static void EnsureTask(object folder, string name, Func<object> register, Action<object> verify)
        {
            var existing = FindTask(folder, name);
            if (existing != null)
            {
                verify(existing);
                return;
            }
            var created = register();
            try { verify(created); }
            catch { ((dynamic)folder).DeleteTask(name, 0); throw; }
        }

        private static object Register(dynamic scheduler, dynamic root, string name, SecurityIdentifier user)
        {
            dynamic definition = scheduler.NewTask(0);
            definition.RegistrationInfo.Description = "FilesMate 已保存索引的实时恢复";
            definition.Principal.UserId = user.Value;
            definition.Principal.LogonType = InteractiveToken;
            definition.Principal.RunLevel = Highest;
            definition.Settings.Enabled = true;
            definition.Settings.AllowDemandStart = true;
            definition.Settings.DisallowStartIfOnBatteries = false;
            definition.Settings.StopIfGoingOnBatteries = false;
            definition.Settings.ExecutionTimeLimit = "PT0S";
            definition.Settings.MultipleInstances = 0;
            dynamic action = definition.Actions.Create(0);
            action.Path = Path.Combine(ProtectedRoot, NativeName);
            action.Arguments = TaskArguments;
            action.WorkingDirectory = ProtectedRoot;
            string acl = "O:BAG:BAD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x" + ReadAndExecute.ToString("x") + ";;;" + user.Value + ")";
            return root.RegisterTaskDefinition(name, definition, CreateOnly | DoNotAddPrincipal, user.Value, null, InteractiveToken, acl);
        }

        private static void VerifyTask(dynamic task, SecurityIdentifier user)
        {
            VerifyTaskRegistration(task, user);
            VerifyProtectedRoot(ProtectedRoot);
        }

        private static void VerifyTaskRegistration(dynamic task, SecurityIdentifier user)
        {
            var descriptor = new RawSecurityDescriptor((string)task.GetSecurityDescriptor(7));
            VerifyAcl(descriptor, user);
            dynamic def = task.Definition;
            if (!(bool)task.Enabled || !(bool)def.Settings.AllowDemandStart || (int)def.Triggers.Count != 0 || (int)def.Actions.Count != 1 ||
                PrincipalSid((string)def.Principal.UserId) != user || (int)def.Principal.LogonType != InteractiveToken ||
                (int)def.Principal.RunLevel != Highest)
                throw new UnauthorizedAccessException("Unexpected task principal or triggers");
            dynamic action = def.Actions.Item(1);
            if ((int)action.Type != 0 || !SamePath((string)action.Path, Path.Combine(ProtectedRoot, NativeName)) ||
                !SamePath((string)action.WorkingDirectory, ProtectedRoot) || (string)action.Arguments != TaskArguments)
                throw new UnauthorizedAccessException("Unexpected task action");
        }

        private static SecurityIdentifier PrincipalSid(string id)
        {
            return id.StartsWith("S-1-", StringComparison.OrdinalIgnoreCase) ? new SecurityIdentifier(id)
                : (SecurityIdentifier)new NTAccount(id).Translate(typeof(SecurityIdentifier));
        }

        private static void VerifyAcl(RawSecurityDescriptor acl, SecurityIdentifier allowedUser)
        {
            if (!TrustedWriter(acl.Owner) || acl.DiscretionaryAcl == null)
                throw new UnauthorizedAccessException("Unprotected owner or permission list");
            foreach (GenericAce item in acl.DiscretionaryAcl)
            {
                var ace = item as CommonAce;
                if (ace == null || ace.AceQualifier != AceQualifier.AccessAllowed)
                    throw new UnauthorizedAccessException("Unexpected permission entry");
                if (TrustedWriter(ace.SecurityIdentifier)) continue;
                if ((allowedUser != null && ace.SecurityIdentifier != allowedUser) ||
                    (unchecked((uint)ace.AccessMask) & ~FileReadExecute) != 0)
                    throw new UnauthorizedAccessException("Untrusted principal can modify authorization");
            }
        }

        private static void VerifyProtectedRootAcl(string directory)
        {
            RequirePlainPath(directory);
            DirectorySecurity acl = Directory.GetAccessControl(directory, AccessControlSections.Owner | AccessControlSections.Access);
            if (!acl.AreAccessRulesProtected) throw new UnauthorizedAccessException("Mutable inherited permissions");
            VerifyAcl(new RawSecurityDescriptor(acl.GetSecurityDescriptorBinaryForm(), 0), null);
        }

        private static void VerifyProtectedRoot(string directory)
        {
            VerifyProtectedRootAcl(directory);
            string stamp = Path.Combine(directory, BundleStamp);
            RequirePlainPath(stamp);
            VerifyFileAcl(stamp);
            using (var input = new FileStream(stamp, FileMode.Open, FileAccess.Read, FileShare.Read))
            {
                byte[] expected = ManifestDigest();
                if (input.Length != expected.Length) throw new BundleMismatch();
                var actual = new byte[expected.Length];
                if (input.Read(actual, 0, actual.Length) != actual.Length || !actual.SequenceEqual(expected))
                    throw new BundleMismatch();
            }
            VerifyCriticalFile(directory, NativeName);
            VerifyCriticalFile(directory, HostName);
            VerifyCriticalFile(directory, "FilesMate.Lertaro.LiveHost.dll");
            VerifyCriticalFile(directory, "Lertaro.Core.dll");
        }

        private sealed class BundleMismatch : IOException { }

        private static bool BundleNeedsRefresh(string directory)
        {
            if (File.Exists(directory)) throw new IOException("Unexpected index component path");
            if (!Directory.Exists(directory)) return true;
            try { VerifyProtectedRoot(directory); return false; }
            catch (Exception error) { if (IsBundleContentMismatch(error)) return true; throw; }
        }

        private static bool IsBundleContentMismatch(Exception error)
        { return error is FileNotFoundException || error is DirectoryNotFoundException || error is BundleMismatch; }

        private static void VerifyCriticalFile(string directory, string name)
        {
            string path = Path.Combine(directory, name);
            RequirePlainPath(path);
            VerifyFileAcl(path);
            WithManifest((relative, hash) => { if (relative == name) VerifyFile(path, hash, null); });
        }

        private static void VerifyFileAcl(string path)
        {
            var acl = File.GetAccessControl(path, AccessControlSections.Owner | AccessControlSections.Access);
            VerifyAcl(new RawSecurityDescriptor(acl.GetSecurityDescriptorBinaryForm(), 0), null);
        }

        private static void VerifyCompleteBundle(string directory)
        {
            VerifyProtectedRoot(directory);
            WithManifest((relative, hash) => {
                string file = Path.Combine(directory, relative);
                RequirePlainPath(file);
                for (string parent = Path.GetDirectoryName(file); !SamePath(parent, directory); parent = Path.GetDirectoryName(parent))
                {
                    var acl = Directory.GetAccessControl(parent, AccessControlSections.Owner | AccessControlSections.Access);
                    VerifyAcl(new RawSecurityDescriptor(acl.GetSecurityDescriptorBinaryForm(), 0), null);
                }
                VerifyFileAcl(file);
                VerifyFile(file, hash, null);
            });
        }

        private static void PrepareProtectedBundle()
        {
            string destination = ProtectedRoot, parent = Path.GetDirectoryName(destination);
            RequirePlainPath(parent);
            using (var update = OpenUpdateLock(parent)) PrepareProtectedBundle(destination, parent);
        }

        private static FileStream OpenUpdateLock(string parent)
        {
            string path = Path.Combine(parent, BundleName + ".update.lock");
            try { return CreateProtectedFile(path); }
            catch (IOException)
            {
                if (!File.Exists(path)) throw;
                RequirePlainPath(path);
                VerifyFileAcl(path);
                return new FileStream(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None);
            }
        }

        private static void PrepareProtectedBundle(string destination, string parent)
        {
            if (!BundleNeedsRefresh(destination))
            {
                try { VerifyCompleteBundle(destination); return; }
                catch (Exception error) { if (!IsBundleContentMismatch(error)) throw; }
            }
            // Only move aside a directory controlled by Windows administrators.
            // A stale version never contributes any bytes to the replacement.
            if (Directory.Exists(destination))
            {
                VerifyProtectedRootAcl(destination);
                VerifyProtectedTree(destination);
            }
            string staging = Path.Combine(parent, BundleName + " " + Guid.NewGuid().ToString("N"));
            var acl = new DirectorySecurity();
            acl.SetSecurityDescriptorSddlForm("O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)");
            Directory.CreateDirectory(staging, acl);
            string source = Path.Combine(AppRoot, "companions", "lertaro-live");
            // The elevated process verifies the exact compiled inventory itself. A caller
            // exit, file replacement or extra DLL in the user's installation cannot enter it.
            try
            {
                WithManifest((relative, hash) => {
                    string original = Path.Combine(source, relative), target = Path.Combine(staging, relative);
                    RequirePlainPath(original);
                    Directory.CreateDirectory(Path.GetDirectoryName(target), acl);
                    VerifyFile(original, hash, target);
                });
                using (var marker = CreateProtectedFile(Path.Combine(staging, BundleStamp)))
                {
                    byte[] digest = ManifestDigest();
                    marker.Write(digest, 0, digest.Length);
                    marker.Flush(true);
                }
                VerifyCompleteBundle(staging);
                PublishBundle(staging, destination);
            }
            finally { if (Directory.Exists(staging)) Directory.Delete(staging, true); }
        }

        private static void VerifyProtectedTree(string directory)
        {
            foreach (string entry in Directory.EnumerateFileSystemEntries(directory))
            {
                RequirePlainPath(entry);
                if (Directory.Exists(entry))
                {
                    var acl = Directory.GetAccessControl(entry, AccessControlSections.Owner | AccessControlSections.Access);
                    VerifyAcl(new RawSecurityDescriptor(acl.GetSecurityDescriptorBinaryForm(), 0), null);
                    VerifyProtectedTree(entry);
                }
                else VerifyFileAcl(entry);
            }
        }

        internal static void PublishBundle(string staging, string destination)
        {
            string backup = null;
            if (Directory.Exists(destination))
            {
                backup = destination + " previous " + Guid.NewGuid().ToString("N");
                Directory.Move(destination, backup);
            }
            try { Directory.Move(staging, destination); }
            catch
            {
                if (backup != null && !Directory.Exists(destination)) Directory.Move(backup, destination);
                throw;
            }
            if (backup == null) return;
            try { Directory.Delete(backup, true); }
            catch (IOException) { }
            catch (UnauthorizedAccessException) { }
        }

        private static byte[] ManifestDigest()
        {
            using (var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream("FilesMate.IndexBundle"))
            using (var sha = SHA256.Create()) return sha.ComputeHash(stream);
        }

        private static void WithManifest(Action<string, string> file)
        {
            using (var reader = new StreamReader(Assembly.GetExecutingAssembly().GetManifestResourceStream("FilesMate.IndexBundle")))
                for (string line; (line = reader.ReadLine()) != null; )
                {
                    var fields = line.Split('\t');
                    if (fields.Length != 2 || fields[0].Split('/').Any(p => p.Length == 0 || p == "." || p == ".." || p.Contains(":") || p.Contains("\\")) ||
                        fields[1].Length != 64 || !fields[1].All(Uri.IsHexDigit))
                        throw new InvalidDataException("Invalid compiled bundle manifest");
                    file(fields[0], fields[1]);
                }
        }

        private static void VerifyFile(string source, string expected, string target)
        {
            using (var input = new FileStream(source, FileMode.Open, FileAccess.Read, FileShare.Read))
            using (var sha = SHA256.Create())
            {
                if (input.Length > 256L * 1024 * 1024 ||
                    !String.Equals(BitConverter.ToString(sha.ComputeHash(input)).Replace("-", ""), expected, StringComparison.OrdinalIgnoreCase))
                    throw new BundleMismatch();
                if (target == null) return;
                input.Position = 0;
                using (var output = CreateProtectedFile(target))
                { input.CopyTo(output); output.Flush(true); }
            }
        }

        private static FileStream CreateProtectedFile(string target)
        {
            var security = new FileSecurity();
            security.SetSecurityDescriptorSddlForm("O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FRFX;;;BU)");
            return new FileStream(target, FileMode.CreateNew, FileSystemRights.Write,
                FileShare.None, 65536, FileOptions.None, security);
        }

        private static void RequirePlainPath(string path)
        {
            for (string item = Path.GetFullPath(path); item != null; item = Path.GetDirectoryName(item))
                if ((File.GetAttributes(item) & FileAttributes.ReparsePoint) != 0)
                    throw new IOException("Reparse points are unsupported in the index component path");
        }

        [DllImport("advapi32.dll", SetLastError = true)]
        private static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
        [DllImport("kernel32.dll")]
        private static extern bool CloseHandle(IntPtr handle);
    }
}
