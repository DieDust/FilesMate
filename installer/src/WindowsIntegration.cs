using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Text;
using Microsoft.Win32;

namespace FilesMate.Setup
{
    public sealed class RegistrationValue
    {
        public object Value { get; set; }
        public RegistryValueKind Kind { get; set; }
    }

    public interface IUninstallRegistrationStore
    {
        IDictionary<string, RegistrationValue> Read(string keyPath);
        void Write(string keyPath, IDictionary<string, RegistrationValue> values);
        void Delete(string keyPath);
    }

    public sealed class CurrentUserUninstallRegistrationStore : IUninstallRegistrationStore
    {
        public IDictionary<string, RegistrationValue> Read(string keyPath)
        {
            using (RegistryKey key = Registry.CurrentUser.OpenSubKey(keyPath, false))
            {
                if (key == null) return null;
                Dictionary<string, RegistrationValue> values = new Dictionary<string, RegistrationValue>(StringComparer.OrdinalIgnoreCase);
                foreach (string name in key.GetValueNames())
                    values[name] = new RegistrationValue
                    {
                        Value = key.GetValue(name, null, RegistryValueOptions.DoNotExpandEnvironmentNames),
                        Kind = key.GetValueKind(name)
                    };
                return values;
            }
        }

        public void Write(string keyPath, IDictionary<string, RegistrationValue> values)
        {
            using (RegistryKey key = Registry.CurrentUser.CreateSubKey(keyPath))
            {
                if (key == null) throw new IOException("Could not create the current-user uninstall registration.");
                foreach (string name in key.GetValueNames()) key.DeleteValue(name, false);
                foreach (KeyValuePair<string, RegistrationValue> item in values)
                    key.SetValue(item.Key, item.Value.Value, item.Value.Kind);
            }
        }

        public void Delete(string keyPath)
        {
            Registry.CurrentUser.DeleteSubKeyTree(keyPath, false);
        }
    }

    public sealed class WindowsIntegration
    {
        private const string UninstallRegistryRoot = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\";

        private readonly string _installRoot;
        private readonly string _version;
        private readonly string _launcherPath;
        private readonly string _applicationPath;
        private readonly string _uninstallerScript;
        private readonly string _startMenuProgramsRoot;
        private readonly string _registryKeyName;
        private readonly string _productId;
        private readonly string _menuFolder;
        private readonly string _appLink;
        private readonly string _uninstallLink;
        private readonly string _registryPath;
        private readonly string _powershell;
        private readonly IUninstallRegistrationStore _registryStore;

        private bool _captured;
        private bool _folderExisted;
        private string _verifiedLegacyMarkerSha;
        private bool _appLinkExisted;
        private bool _uninstallLinkExisted;
        private bool _registryKeyExisted;
        private byte[] _appLinkBytes;
        private byte[] _uninstallLinkBytes;
        private readonly Dictionary<string, RegistrationValue> _oldRegistryValues = new Dictionary<string, RegistrationValue>(StringComparer.OrdinalIgnoreCase);

        public WindowsIntegration(string installRoot, string version, string productId, string registryKeyName,
            string launcherPath, string applicationPath, string uninstallerScript,
            string startMenuProgramsRoot)
            : this(installRoot, version, productId, registryKeyName, launcherPath, applicationPath,
                uninstallerScript, startMenuProgramsRoot, new CurrentUserUninstallRegistrationStore())
        {
        }

        public WindowsIntegration(string installRoot, string version, string productId, string registryKeyName,
            string launcherPath, string applicationPath, string uninstallerScript,
            string startMenuProgramsRoot, IUninstallRegistrationStore registryStore)
        {
            _installRoot = Path.GetFullPath(installRoot);
            _version = version;
            _productId = productId;
            _registryKeyName = registryKeyName;
            _launcherPath = Path.GetFullPath(launcherPath);
            _applicationPath = Path.GetFullPath(applicationPath);
            _uninstallerScript = Path.GetFullPath(uninstallerScript);
            _startMenuProgramsRoot = Path.GetFullPath(startMenuProgramsRoot);
            string displayName = InstallChannel.ForProduct(productId).DisplayName;
            _menuFolder = Path.Combine(_startMenuProgramsRoot, displayName);
            _appLink = Path.Combine(_menuFolder, displayName + ".lnk");
            _uninstallLink = Path.Combine(_menuFolder, "Uninstall " + displayName + ".lnk");
            _registryPath = UninstallRegistryRoot + ValidateRegistryKeyName(registryKeyName);
            if (registryStore == null) throw new ArgumentNullException("registryStore");
            _registryStore = registryStore;
            string windows = Environment.GetFolderPath(Environment.SpecialFolder.Windows);
            _powershell = Path.Combine(windows, "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
            if (!IsSameOrChild(_launcherPath, _installRoot) || !IsSameOrChild(_applicationPath, _installRoot) ||
                !IsSameOrChild(_uninstallerScript, _installRoot))
                throw new InvalidDataException("Integration targets must be inside the selected install folder.");
            CaptureVerifiedLegacyMigration();
        }

        private void CaptureVerifiedLegacyMigration()
        {
            string legacy = Path.Combine(_installRoot, "Launch-FilesMate-Test-Beta.cmd");
            string markerPath = Path.Combine(_installRoot, SetupCore.MarkerFileName);
            if (!String.Equals(_launcherPath, Path.Combine(_installRoot, "filesmate-rust.exe"), StringComparison.OrdinalIgnoreCase) || !File.Exists(_appLink) || !File.Exists(markerPath)) return;
            if (!String.Equals(Path.GetFullPath(ReadShortcutTarget(_appLink)), legacy, StringComparison.OrdinalIgnoreCase)) return;
            SetupCore.EnsureNoReparsePointsInExistingPath(markerPath);
            if (new FileInfo(markerPath).Length > 262144) throw new InvalidDataException("Owner marker too large.");
            byte[] bytes = File.ReadAllBytes(markerPath);
            OwnerMarker raw;
            using (var input = new MemoryStream(bytes)) raw = (OwnerMarker)new System.Runtime.Serialization.Json.DataContractJsonSerializer(typeof(OwnerMarker)).ReadObject(input);
            var owner = SetupCore.InspectOwnedInstallation(_installRoot, _productId, raw.ProfileRoot);
            bool ownsLegacy = false;
            foreach (var file in owner.Files) if (String.Equals(file.Path, "Launch-FilesMate-Test-Beta.cmd", StringComparison.OrdinalIgnoreCase)) ownsLegacy = true;
            if (!ownsLegacy || !File.Exists(legacy)) throw new InvalidDataException("Legacy shortcut target is not owned by this installation.");
            _verifiedLegacyMarkerSha = SetupCore.Sha256(bytes);
        }

        private bool IsVerifiedLegacyMigration(string target)
        {
            if (_verifiedLegacyMarkerSha == null || !String.Equals(Path.GetFullPath(target), Path.Combine(_installRoot, "Launch-FilesMate-Test-Beta.cmd"), StringComparison.OrdinalIgnoreCase)) return false;
            string marker = Path.Combine(_installRoot, SetupCore.MarkerFileName);
            SetupCore.EnsureNoReparsePointsInExistingPath(marker);
            return File.Exists(marker) && String.Equals(SetupCore.Sha256File(marker), _verifiedLegacyMarkerSha, StringComparison.OrdinalIgnoreCase);
        }

        public string MenuFolder { get { return _menuFolder; } }
        public string AppShortcutPath { get { return _appLink; } }
        public string UninstallShortcutPath { get { return _uninstallLink; } }
        public string RegistryPath { get { return _registryPath; } }

        public void Apply()
        {
            CaptureSnapshot();
            Preflight();
            try
            {
                if (!Directory.Exists(_menuFolder)) Directory.CreateDirectory(_menuFolder);
                SetupCore.EnsureNoReparsePointsInExistingPath(_menuFolder);
                CreateShortcut(_appLink, _launcherPath, "", _installRoot, _applicationPath + ",0", InstallChannel.ForProduct(_productId).DisplayName);
                string uninstallArgs = BuildUninstallArguments();
                CreateShortcut(_uninstallLink, _powershell, uninstallArgs, _startMenuProgramsRoot, _powershell + ",0", "Uninstall " + InstallChannel.ForProduct(_productId).DisplayName);
                WriteUninstallRegistryEntry(uninstallArgs);
            }
            catch
            {
                Rollback();
                throw;
            }
        }

        public void Rollback()
        {
            if (!_captured) return;
            List<string> failures = new List<string>();
            try { RestoreLink(_appLink, _appLinkExisted, _appLinkBytes); }
            catch (Exception ex) { failures.Add("application shortcut: " + ex.Message); }
            try { RestoreLink(_uninstallLink, _uninstallLinkExisted, _uninstallLinkBytes); }
            catch (Exception ex) { failures.Add("uninstall shortcut: " + ex.Message); }
            try { RestoreRegistry(); }
            catch (Exception ex) { failures.Add("uninstall registry entry: " + ex.Message); }
            try
            {
                if (!_folderExisted && Directory.Exists(_menuFolder) && !Directory.EnumerateFileSystemEntries(_menuFolder).Any())
                    Directory.Delete(_menuFolder, false);
            }
            catch (Exception ex) { failures.Add("Start Menu folder: " + ex.Message); }
            _captured = false;
            if (failures.Count != 0) throw new IOException("Could not fully restore setup integration state: " + String.Join(" | ", failures.ToArray()));
        }

        private void CaptureSnapshot()
        {
            if (_captured) return;
            SetupCore.EnsureNoReparsePointsInExistingPath(_startMenuProgramsRoot);
            _folderExisted = Directory.Exists(_menuFolder);
            if (_folderExisted) SetupCore.EnsureNoReparsePointsInExistingPath(_menuFolder);
            if (File.Exists(_appLink))
            {
                _appLinkExisted = true;
                _appLinkBytes = File.ReadAllBytes(_appLink);
            }
            if (File.Exists(_uninstallLink))
            {
                _uninstallLinkExisted = true;
                _uninstallLinkBytes = File.ReadAllBytes(_uninstallLink);
            }
            IDictionary<string, RegistrationValue> values = _registryStore.Read(_registryPath);
            if (values != null)
            {
                _registryKeyExisted = true;
                foreach (KeyValuePair<string, RegistrationValue> item in values)
                    _oldRegistryValues[item.Key] = new RegistrationValue { Value = item.Value.Value, Kind = item.Value.Kind };
            }
            _captured = true;
        }

        private void Preflight()
        {
            if (File.Exists(_menuFolder)) throw new IOException("The FilesMate Start Menu path is occupied by a file.");
            if (_appLinkExisted)
            {
                string target = ReadShortcutTarget(_appLink);
                if (!String.Equals(Path.GetFullPath(target), _launcherPath, StringComparison.OrdinalIgnoreCase) && !IsVerifiedLegacyMigration(target))
                    throw new IOException("The FilesMate application shortcut name is already used by another target.");
            }
            if (_uninstallLinkExisted)
            {
                ShortcutData existing = ReadShortcut(_uninstallLink);
                if (!String.Equals(Path.GetFullPath(existing.TargetPath), _powershell, StringComparison.OrdinalIgnoreCase) ||
                    existing.Arguments.IndexOf(_uninstallerScript, StringComparison.OrdinalIgnoreCase) < 0)
                    throw new IOException("The FilesMate uninstaller shortcut name is already used by another target.");
            }
            if (_registryKeyExisted)
            {
                RegistrationValue installedValue;
                object installedAt = _oldRegistryValues.TryGetValue("InstallLocation", out installedValue)
                    ? installedValue.Value : null;
                if (installedAt == null || !String.Equals(Path.GetFullPath(Convert.ToString(installedAt)), _installRoot, StringComparison.OrdinalIgnoreCase))
                    throw new IOException("The FilesMate uninstall registration belongs to another install path.");
            }
        }

        private string BuildUninstallArguments()
        {
            return "-NoLogo -NoProfile -STA -WindowStyle Hidden -ExecutionPolicy Bypass -File " +
                Quote(_uninstallerScript) + " -InstallRoot " + Quote(_installRoot) +
                " -ProductId " + Quote(_productId) + " -StartMenuRoot " + Quote(_menuFolder) +
                " -UninstallKeyName " + Quote(_registryKeyName);
        }

        private void WriteUninstallRegistryEntry(string arguments)
        {
            Dictionary<string, RegistrationValue> values = new Dictionary<string, RegistrationValue>(StringComparer.OrdinalIgnoreCase);
            foreach (KeyValuePair<string, RegistrationValue> old in _oldRegistryValues)
                values[old.Key] = new RegistrationValue { Value = old.Value.Value, Kind = old.Value.Kind };
            values["DisplayName"] = StringValue(InstallChannel.ForProduct(_productId).DisplayName);
            values["DisplayVersion"] = StringValue(_version);
            values["Publisher"] = StringValue("FilesMate");
            values["InstallLocation"] = StringValue(_installRoot);
            values["DisplayIcon"] = StringValue("\"" + _applicationPath + "\",0");
            values["UninstallString"] = StringValue(Quote(_powershell) + " " + arguments);
            values["NoModify"] = new RegistrationValue { Value = 1, Kind = RegistryValueKind.DWord };
            values["NoRepair"] = new RegistrationValue { Value = 1, Kind = RegistryValueKind.DWord };
            _registryStore.Write(_registryPath, values);
        }

        private void RestoreRegistry()
        {
            IDictionary<string, RegistrationValue> current = _registryStore.Read(_registryPath);
            if (!_registryKeyExisted)
            {
                if (current != null)
                {
                    HashSet<string> setupValues = new HashSet<string>(new string[] {
                        "DisplayName", "DisplayVersion", "Publisher", "InstallLocation", "DisplayIcon",
                        "UninstallString", "NoModify", "NoRepair"
                    }, StringComparer.OrdinalIgnoreCase);
                    Dictionary<string, RegistrationValue> unrelated = new Dictionary<string, RegistrationValue>(StringComparer.OrdinalIgnoreCase);
                    foreach (KeyValuePair<string, RegistrationValue> item in current)
                    {
                        if (!setupValues.Contains(item.Key)) unrelated[item.Key] = item.Value;
                    }
                    if (unrelated.Count == 0) _registryStore.Delete(_registryPath);
                    else _registryStore.Write(_registryPath, unrelated);
                }
                return;
            }
            if (current == null) throw new IOException("The pre-existing uninstall registration disappeared.");
            _registryStore.Write(_registryPath, _oldRegistryValues);
        }

        private static RegistrationValue StringValue(string value)
        {
            return new RegistrationValue { Value = value, Kind = RegistryValueKind.String };
        }

        private void CreateShortcut(string linkPath, string targetPath, string arguments,
            string workingDirectory, string icon, string description)
        {
            Type shellType = Type.GetTypeFromProgID("WScript.Shell", true);
            object shell = Activator.CreateInstance(shellType);
            object shortcut = null;
            try
            {
                shortcut = shellType.InvokeMember("CreateShortcut", BindingFlags.InvokeMethod, null, shell, new object[] { linkPath });
                SetComProperty(shortcut, "TargetPath", targetPath);
                SetComProperty(shortcut, "Arguments", arguments);
                SetComProperty(shortcut, "WorkingDirectory", workingDirectory);
                SetComProperty(shortcut, "IconLocation", icon);
                SetComProperty(shortcut, "Description", description);
                SetComProperty(shortcut, "WindowStyle", 7);
                shortcut.GetType().InvokeMember("Save", BindingFlags.InvokeMethod, null, shortcut, null);
            }
            finally
            {
                if (shortcut != null && Marshal.IsComObject(shortcut)) Marshal.FinalReleaseComObject(shortcut);
                if (Marshal.IsComObject(shell)) Marshal.FinalReleaseComObject(shell);
            }
        }

        private static void SetComProperty(object target, string name, object value)
        {
            target.GetType().InvokeMember(name, BindingFlags.SetProperty, null, target, new object[] { value });
        }

        private static string ReadShortcutTarget(string linkPath)
        {
            return ReadShortcut(linkPath).TargetPath;
        }

        private static ShortcutData ReadShortcut(string linkPath)
        {
            Type shellType = Type.GetTypeFromProgID("WScript.Shell", true);
            object shell = Activator.CreateInstance(shellType);
            object shortcut = null;
            try
            {
                shortcut = shellType.InvokeMember("CreateShortcut", BindingFlags.InvokeMethod, null, shell, new object[] { linkPath });
                return new ShortcutData
                {
                    TargetPath = Convert.ToString(shortcut.GetType().InvokeMember("TargetPath", BindingFlags.GetProperty, null, shortcut, null)),
                    Arguments = Convert.ToString(shortcut.GetType().InvokeMember("Arguments", BindingFlags.GetProperty, null, shortcut, null))
                };
            }
            finally
            {
                if (shortcut != null && Marshal.IsComObject(shortcut)) Marshal.FinalReleaseComObject(shortcut);
                if (Marshal.IsComObject(shell)) Marshal.FinalReleaseComObject(shell);
            }
        }

        private void RestoreLink(string path, bool existed, byte[] bytes)
        {
            if (existed)
            {
                if (!Directory.Exists(Path.GetDirectoryName(path))) Directory.CreateDirectory(Path.GetDirectoryName(path));
                File.WriteAllBytes(path, bytes);
            }
            else if (File.Exists(path)) File.Delete(path);
        }

        private static string ValidateRegistryKeyName(string name)
        {
            if (String.IsNullOrWhiteSpace(name) || name.IndexOf('\\') >= 0 || name.IndexOf('/') >= 0)
                throw new InvalidDataException("Invalid uninstall registry key name.");
            foreach (char c in name)
                if (!(Char.IsLetterOrDigit(c) || c == '.' || c == '-' || c == '_'))
                    throw new InvalidDataException("Invalid uninstall registry key name.");
            return name;
        }

        public static string Quote(string argument)
        {
            if (argument == null) throw new ArgumentNullException("argument");
            StringBuilder result = new StringBuilder();
            result.Append('"');
            int slashes = 0;
            foreach (char c in argument)
            {
                if (c == '\\') { slashes++; continue; }
                if (c == '"')
                {
                    result.Append('\\', slashes * 2 + 1);
                    result.Append('"');
                    slashes = 0;
                    continue;
                }
                result.Append('\\', slashes);
                slashes = 0;
                result.Append(c);
            }
            result.Append('\\', slashes * 2);
            result.Append('"');
            return result.ToString();
        }

        private static bool IsSameOrChild(string candidate, string root)
        {
            string c = Path.GetFullPath(candidate).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
            string r = Path.GetFullPath(root).TrimEnd(Path.DirectorySeparatorChar, Path.AltDirectorySeparatorChar);
            return String.Equals(c, r, StringComparison.OrdinalIgnoreCase) ||
                c.StartsWith(r + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase);
        }

        private sealed class ShortcutData
        {
            public string TargetPath;
            public string Arguments;
        }
    }
}
