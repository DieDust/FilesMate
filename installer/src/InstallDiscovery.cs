using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Text;
using Microsoft.Win32;
using Microsoft.Win32.SafeHandles;

namespace FilesMate.Setup
{
    internal sealed class InstallChannel
    {
        public string ProductId;
        public string DisplayName;
        public string ProgramFolder;
        public string LegacyProgramFolder;
        public string ProfileFolder;
        public string DefaultProgramPath(string local) { return Path.Combine(local, "Programs", ProgramFolder); }
        public string ProfilePath(string local) { return Path.Combine(local, ProfileFolder, "Profile"); }
        public static readonly InstallChannel[] Known = {
            new InstallChannel { ProductId = "FilesMate.TestBeta.Latest", DisplayName = "FilesMate Test Beta", ProgramFolder = "FilesMate Test Beta", LegacyProgramFolder = "FilesMate-Test-Beta-App", ProfileFolder = "FilesMate-Test-Beta" },
            new InstallChannel { ProductId = "FilesMate.TestBeta.StartupP0", DisplayName = "FilesMate Startup P0", ProgramFolder = "FilesMate", LegacyProgramFolder = "FilesMate-Startup-P0-App", ProfileFolder = "FilesMate-Test-Beta-StartupP0" }
        };
        public static InstallChannel ForProduct(string productId)
        {
            InstallChannel channel = Known.SingleOrDefault(c => c.ProductId == productId);
            if (channel == null) throw new InvalidDataException("不支持的安装通道：" + productId);
            return channel;
        }
    }

    internal sealed class InstalledChoice
    {
        public InstallChannel Channel;
        public string Root;
        public string Version;
        public string Profile;
        public override string ToString() { return Channel.DisplayName + " · " + Version + " · " + Root; }
    }

    internal enum InstallDisposition { FreshInstall, SameChannelUpgrade, RecognizedUnsupported, Unconfirmed }
    internal sealed class InstallAssessment
    {
        public InstallDisposition Disposition;
        public InstalledChoice Existing;
        public string Message;
    }

    internal static class InstallDiscovery
    {
        private const uint QueryProcess = 0x1000; // PROCESS_QUERY_LIMITED_INFORMATION
        private const uint SynchronizeProcess = 0x00100000;
        private const uint WaitTimeout = 258;
        private const uint StillActive = 259;
        private const int ErrorAccessDenied = 5;
        private const int ErrorInvalidParameter = 87;

        internal sealed class ProcessPathDenied : IOException
        {
            internal ProcessPathDenied(int id) : base("Windows 禁止读取进程 " + id + " 的可执行文件路径。",
                new Win32Exception(ErrorAccessDenied)) { }
        }

        internal sealed class RunningInstallImage
        {
            internal string Path;
            internal long Started;
            internal string UserSid;
        }

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern SafeProcessHandle OpenProcess(uint access, bool inherit, int id);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern uint WaitForSingleObject(SafeProcessHandle process, uint milliseconds);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool GetExitCodeProcess(SafeProcessHandle process, out uint status);

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool QueryFullProcessImageName(SafeProcessHandle process, uint flags, StringBuilder name, ref uint size);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool GetProcessTimes(SafeProcessHandle process, out long creation, out long exit, out long kernel, out long user);

        [DllImport("advapi32.dll", SetLastError = true)]
        private static extern bool OpenProcessToken(SafeProcessHandle process, uint access, out IntPtr token);

        [DllImport("kernel32.dll")]
        private static extern bool CloseHandle(IntPtr handle);

        private static bool IsRunning(SafeProcessHandle handle, int id, bool canSynchronize)
        {
            if (canSynchronize)
            {
                uint result = WaitForSingleObject(handle, 0);
                if (result == 0) return false;
                if (result == WaitTimeout) return true;
            }
            else
            {
                uint status;
                if (GetExitCodeProcess(handle, out status)) return status == StillActive;
            }
            throw ProcessIdentityError(id, Marshal.GetLastWin32Error());
        }

        private static IOException ProcessIdentityError(int id, int code)
        {
            return new IOException("无法核实进程状态（PID " + id + "，Windows " + code + "）。",
                new Win32Exception(code));
        }

        // Only a denial before the image is identified can fall back to file occupation.
        // Process owner failures after an exact match can never authorize a close.
        internal static RunningInstallImage ReadRunningInstallImage(int id, string target, bool includeOwner)
        {
            bool canSynchronize = true;
            var process = OpenProcess(QueryProcess | SynchronizeProcess, false, id);
            if (process.IsInvalid && Marshal.GetLastWin32Error() == ErrorAccessDenied)
            {
                process.Dispose();
                canSynchronize = false;
                process = OpenProcess(QueryProcess, false, id);
            }
            using (process)
            {
                if (process.IsInvalid)
                {
                    int error = Marshal.GetLastWin32Error();
                    if (error == ErrorInvalidParameter) return null;
                    if (error == ErrorAccessDenied) throw new ProcessPathDenied(id);
                    throw ProcessIdentityError(id, error);
                }
                if (!IsRunning(process, id, canSynchronize)) return null;
                var name = new StringBuilder(32768);
                uint length = (uint)name.Capacity;
                if (!QueryFullProcessImageName(process, 0, name, ref length))
                {
                    int error = Marshal.GetLastWin32Error();
                    if (!IsRunning(process, id, canSynchronize)) return null;
                    if (error == ErrorAccessDenied) throw new ProcessPathDenied(id);
                    throw ProcessIdentityError(id, error);
                }

                string executable = Path.GetFullPath(name.ToString());
                if (!IsInstallProcessPath(target, executable)) return null;
                long creation, exit, kernel, user;
                if (!GetProcessTimes(process, out creation, out exit, out kernel, out user))
                {
                    int error = Marshal.GetLastWin32Error();
                    if (!IsRunning(process, id, canSynchronize)) return null;
                    throw ProcessIdentityError(id, error);
                }
                var result = new RunningInstallImage { Path = executable, Started = creation };
                if (includeOwner)
                {
                    IntPtr token;
                    if (!OpenProcessToken(process, 8, out token))
                    {
                        int error = Marshal.GetLastWin32Error();
                        if (!IsRunning(process, id, canSynchronize)) return null;
                        if (error != ErrorAccessDenied) throw ProcessIdentityError(id, error);
                    }
                    else
                    {
                        try
                        {
                            using (var identity = new WindowsIdentity(token)) result.UserSid = identity.User.Value;
                        }
                        finally { CloseHandle(token); }
                    }
                }
                return IsRunning(process, id, canSynchronize) ? result : null;
            }
        }

        internal static bool IsInstallProcessPath(string target, string executable) {
            string prefix=Path.GetFullPath(target).TrimEnd('\\')+"\\";
            return Path.GetFullPath(executable).StartsWith(prefix,StringComparison.OrdinalIgnoreCase);
        }
        internal static void RequireClosedProcesses(string target) {
            string[] names={"filesmate_rust","filesmate-rust","fm-shell-menu-host","FilesMate.Lertaro.Host","FilesMate.Lertaro.LiveHost","FilesMate.Lertaro.SourceCapture","filesmate-index-worker","filesmate-mf-waveform-worker","filesmate-office-preview-x64","filesmate-office-preview-x86"};
            RequireClosedProcesses(target, names.Select(n => n + ".exe"));
        }
        internal static void RequireClosedProcesses(string target, IEnumerable<string> ownedExecutables,
            ExecutableGate transaction = null)
        {
            var paths = ownedExecutables.Where(ExecutableGate.IsExecutable)
                .Select(path => Path.GetFullPath(Path.Combine(target, path.Replace('/', '\\'))))
                .Distinct(StringComparer.OrdinalIgnoreCase).ToArray();
            if (paths.Any(path => !IsInstallProcessPath(target, path)))
                throw new IOException("更新检查中的程序路径超出所选安装目录。");
            var unreadableNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (string name in paths.Select(Path.GetFileNameWithoutExtension).Distinct(StringComparer.OrdinalIgnoreCase))
            {
                foreach (var process in System.Diagnostics.Process.GetProcessesByName(name))
                {
                    using (process)
                    {
                        try
                        {
                            var image = ReadRunningInstallImage(process.Id, target, false);
                            if (image != null)
                                throw new IOException("所选安装的程序仍在运行。请从通知区域退出 FilesMate 后重试。\r\n"
                                    + image.Path + "（PID " + process.Id + "）");
                        }
                        catch (ProcessPathDenied) { unreadableNames.Add(name); }
                    }
                }
            }

            string blocker = FindExecutableBlocker(paths, unreadableNames, transaction);
            if (blocker != null) throw new IOException(blocker);
        }

        internal static string FindExecutableBlocker(IEnumerable<string> paths, ISet<string> unreadableNames,
            ExecutableGate transaction = null)
        {
            if (unreadableNames.Count == 0) return null;
            foreach (string path in paths)
            {
                if (!unreadableNames.Contains(Path.GetFileNameWithoutExtension(path))) continue;
                int error = ExecutableGate.ProbeIdle(path, transaction);
                if (error == 0) continue;
                if (error == 32 || error == 33 || error == 1224)
                    return "所选安装的程序文件仍在使用。请从通知区域退出 FilesMate，并等后台任务结束后重试。"
                        + "\r\n" + path + "（Windows " + error + "）";
                throw new IOException("无法打开所选安装的程序文件以更新。"
                    + "\r\n" + path + "（Windows " + error + "）", new Win32Exception(error));
            }
            return null;
        }

        private const string UninstallRoot = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\";
        internal static string ReadRegisteredRoot(string productId, IUninstallRegistrationStore store = null)
        {
            string keyPath = UninstallRoot + productId;
            if (store != null)
            {
                var values = store.Read(keyPath);
                RegistrationValue location;
                return values != null && values.TryGetValue("InstallLocation", out location) ? location.Value as string : null;
            }
            using (RegistryKey key = Registry.CurrentUser.OpenSubKey(keyPath, false))
                return key == null ? null : key.GetValue("InstallLocation", null, RegistryValueOptions.DoNotExpandEnvironmentNames) as string;
        }

        internal static List<InstalledChoice> Discover(string local, Func<string, string> registeredRoot, List<string> warnings, InstallChannel requested = null)
        {
            var result = new List<InstalledChoice>();
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (InstallChannel channel in requested == null ? InstallChannel.Known : new[] { requested })
            {
                string registered = null;
                try { registered = registeredRoot(channel.ProductId); }
                catch (Exception ex) { warnings.Add(channel.DisplayName + " 注册信息不可读：" + ex.Message); }
                foreach (string candidate in new[] { registered, channel.DefaultProgramPath(local), Path.Combine(local, channel.LegacyProgramFolder) })
                {
                    if (String.IsNullOrWhiteSpace(candidate)) continue;
                    try
                    {
                        if (!Path.IsPathRooted(candidate)) throw new InvalidDataException("注册路径不是绝对路径。");
                        string full = Path.GetFullPath(candidate);
                        if (!Directory.Exists(full) || !seen.Add(channel.ProductId + "|" + full.TrimEnd('\\'))) continue;
                        // Do not infer ownership from registry or directory names alone.
                        OwnerMarker owner = SetupCore.InspectOwnedInstallation(full, channel.ProductId, channel.ProfilePath(local));
                        result.Add(new InstalledChoice { Channel = channel, Root = full, Version = owner.Version, Profile = owner.ProfileRoot });
                    }
                    catch (Exception ex) { warnings.Add(channel.DisplayName + " · " + candidate + "：" + ex.Message); }
                }
            }
            return result;
        }

        // Read-only preflight shared by manual selection and the explicit Check button.
        // A known product is trusted only after the full owner/path/hash inspection.
        internal static InstallAssessment AssessTarget(string target, InstallChannel requested, string local)
        {
            try
            {
                if (String.IsNullOrWhiteSpace(target) || !Path.IsPathRooted(target))
                    throw new InvalidDataException("Choose an absolute installation directory.");
                target = Path.GetFullPath(target);
                SetupCore.EnsureNoReparsePointsInExistingPath(target);
                if (File.Exists(target)) throw new InvalidDataException("The target is a file.");
                if (String.Equals(target, Path.GetPathRoot(target), StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException("A drive root cannot be an installation directory.");
                foreach (var special in new[] { Environment.SpecialFolder.Windows, Environment.SpecialFolder.ProgramFiles, Environment.SpecialFolder.ProgramFilesX86 })
                {
                    string root = Environment.GetFolderPath(special);
                    if (String.IsNullOrEmpty(root)) continue;
                    root = Path.GetFullPath(root).TrimEnd('\\');
                    if (target.Equals(root, StringComparison.OrdinalIgnoreCase) || target.StartsWith(root + "\\", StringComparison.OrdinalIgnoreCase))
                        throw new InvalidDataException("Choose a writable folder outside Windows and Program Files.");
                }
                if (!Directory.Exists(target) || !Directory.EnumerateFileSystemEntries(target).Any())
                    return new InstallAssessment { Disposition = InstallDisposition.FreshInstall, Message = "New or empty directory. This is a new installation, not migration of an existing profile." };
                string requestedError = null;
                foreach (InstallChannel known in InstallChannel.Known.OrderByDescending(c => c.ProductId == requested.ProductId))
                {
                    try
                    {
                        OwnerMarker owner = SetupCore.InspectOwnedInstallation(target, known.ProductId, known.ProfilePath(local));
                        var existing = new InstalledChoice { Channel = known, Root = target, Version = owner.Version, Profile = owner.ProfileRoot };
                        bool same = known.ProductId == requested.ProductId;
                        return new InstallAssessment { Disposition = same ? InstallDisposition.SameChannelUpgrade : InstallDisposition.RecognizedUnsupported,
                            Existing = existing, Message = same
                            ? "Verified same-channel installation. Update in place; retain the existing profile and index: " + owner.ProfileRoot
                            : "Recognized installation in another channel (" + known.DisplayName + "). This package cannot update it. Nothing has been changed." };
                    }
                    catch (Exception ex) { if (known.ProductId == requested.ProductId) requestedError = ex.Message; }
                }
                return new InstallAssessment { Disposition = InstallDisposition.Unconfirmed, Message = "Cannot verify this installation; nothing has been changed. Do not delete the profile or fabricate an owner marker. " + requestedError };
            }
            catch (Exception ex) { return new InstallAssessment { Disposition = InstallDisposition.Unconfirmed, Message = "Cannot verify this installation; nothing has been changed. " + ex.Message }; }
        }

        internal static InstalledChoice InspectTarget(string target, InstallChannel channel, string local)
        {
            InstallAssessment result = AssessTarget(target, channel, local);
            if (result.Disposition == InstallDisposition.FreshInstall) return null;
            if (result.Disposition == InstallDisposition.SameChannelUpgrade) return result.Existing;
            throw new InvalidDataException(result.Message);
        }
    }
}
