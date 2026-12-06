using System;
using System.IO;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Windows.Forms;
using System.Threading.Tasks;
using System.Threading;
using System.Diagnostics;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Security.Principal;
using System.Text;
using System.Text.RegularExpressions;

namespace FilesMate.Setup
{
    internal static partial class SetupApp
    {
        private const uint ShcneUpdateItem = 0x00002000;
        private const uint ShcnfPathW = 0x0005;
        private const string UninstallRelativePath = "Uninstall-FilesMate-Test-Beta.ps1";

        [System.Runtime.InteropServices.DllImport("shell32.dll", CharSet = System.Runtime.InteropServices.CharSet.Unicode, ExactSpelling = true)]
        private static extern void SHChangeNotify(uint eventId, uint flags, string path, IntPtr unused);

        private static string LocalApplicationData() {
#if SETUP_ISOLATED_QA
            // Only a separately compiled test binary has this branch. Never distributed.
            string root=Environment.GetEnvironmentVariable("FILESMATE_OWN_SETUP_QA_ROOT");
#if NSIS_WORKER
            string fixture = Path.GetFullPath(BuildIdentity.QaRoot);
            if (String.IsNullOrEmpty(root) || !String.Equals(Path.GetFullPath(root), fixture, StringComparison.OrdinalIgnoreCase)
                || !Directory.Exists(fixture)) throw new IOException("A dedicated NSIS QA fixture is required.");
            var full = fixture;
#elif SETUP_INTERACTIVE_QA
            string fixture = Path.Combine(Path.GetDirectoryName(Application.ExecutablePath), "ui");
            if (String.IsNullOrEmpty(root) || !String.Equals(Path.GetFullPath(root), fixture, StringComparison.OrdinalIgnoreCase)
                || !Directory.Exists(fixture)) throw new IOException("A dedicated interactive QA fixture is required.");
            var full = fixture;
            if (!String.Equals(Environment.GetEnvironmentVariable("LOCALAPPDATA"), Path.Combine(full, "local"), StringComparison.OrdinalIgnoreCase))
                throw new IOException("QA LOCALAPPDATA escaped fixture");
#else
            if(String.IsNullOrEmpty(root)||!Directory.Exists(root)||(!String.Equals(Path.GetFullPath(root),@"C:\FilesMate-QA\2026-11-22\task\fm-upgrade66-integration01\prod36",StringComparison.OrdinalIgnoreCase) && !String.Equals(Path.GetFullPath(root),@"C:\FilesMate-QA\2026-11-22\task\fm-upgrade66-integration01\body64",StringComparison.OrdinalIgnoreCase) && !String.Equals(Path.GetFullPath(root),@"C:\FilesMate-QA\2026-11-22\task\fm-upgrade66-integration01\delete65",StringComparison.OrdinalIgnoreCase)))throw new IOException("A dedicated existing QA root is required.");
            var full=Path.GetFullPath(root);
            if((!String.Equals(full,@"C:\FilesMate-QA\2026-11-22\task\fm-upgrade66-integration01\prod36",StringComparison.OrdinalIgnoreCase) && !String.Equals(full,@"C:\FilesMate-QA\2026-11-22\task\fm-upgrade66-integration01\body64",StringComparison.OrdinalIgnoreCase) && !String.Equals(full,@"C:\FilesMate-QA\2026-11-22\task\fm-upgrade66-integration01\delete65",StringComparison.OrdinalIgnoreCase))) throw new IOException("Wrong fixture");
#endif
            SetupCore.EnsureNoReparsePointsInExistingPath(full);
            if(!String.Equals(Path.GetFullPath(Path.GetTempPath()).TrimEnd(Path.DirectorySeparatorChar),Path.Combine(full,"temp"),StringComparison.OrdinalIgnoreCase))throw new IOException("QA TEMP escaped fixture");
            return Path.Combine(full,"local");
#else
            return Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
#endif
        }
        private static string RegisteredRoot(string productId, IUninstallRegistrationStore registration = null) {
#if SETUP_ISOLATED_QA
            string basePath=Path.GetDirectoryName(LocalApplicationData());
            string entry=Path.Combine(basePath,"registered-"+productId+".txt");
            if(!File.Exists(entry))return null;
            SetupCore.EnsureNoReparsePointsInExistingPath(entry);
            string path=Path.GetFullPath(File.ReadAllText(entry).Trim());
            if(!path.StartsWith(basePath+Path.DirectorySeparatorChar,StringComparison.OrdinalIgnoreCase))throw new IOException("QA registration outside fixture");
            SetupCore.EnsureNoReparsePointsInExistingPath(path);return path;
#else
            string path = InstallDiscovery.ReadRegisteredRoot(productId, registration);
            if (String.IsNullOrWhiteSpace(path)) return null;
            path = path.Trim();
            if (!Path.IsPathRooted(path))
                throw new InvalidDataException("已登记的 FilesMate 安装目录不是绝对路径。");
            return Path.GetFullPath(path);
#endif
        }
        [STAThread]
        private static int Main()
        {
#if NSIS_WORKER
            return RunNsisWorker(Environment.GetCommandLineArgs().Skip(1).ToArray());
#else
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            try
            {
                string[] arguments = Environment.GetCommandLineArgs();
                if (arguments.Length == 3 && arguments[1] == "--filesmate-update")
                {
                    EnsureSupportedPlatform();
                    RunInAppUpdate(arguments[2], Application.ExecutablePath, LocalApplicationData(),
                        null, null, LaunchInstalledVerified, true);
                }
                else
                {
                    if (arguments.Skip(1).Any(arg => arg == "--filesmate-update"))
                        throw new InvalidDataException("应用内更新请求格式无效。");
                    RunSetup();
                }
                return 0;
            }
            catch (Exception ex)
            {
#if SETUP_ISOLATED_QA
                File.WriteAllText(Path.Combine(Path.GetDirectoryName(LocalApplicationData()),"outcome.txt"),ex.ToString());
#else
                MessageBox.Show("安装或更新未完成，未请求管理员权限。请保留原文件和配置。\r\n\r\n" +
                    ex.Message, InstallChannel.ForProduct(BuildIdentity.ProductId).DisplayName + " 安装 / 更新", MessageBoxButtons.OK, MessageBoxIcon.Error);
#endif
                return 1;
            }
#endif
        }

        private static void RunSetup()
        {
            EnsureSupportedPlatform();
            RunUnifiedWizard();
        }

        private static void EnsureSupportedPlatform()
        {
            // Windows-provided ICU is a host import. Do not silently install an
            // application that the Windows loader cannot start on this machine.
            if (!Environment.Is64BitOperatingSystem || !File.Exists(Path.Combine(Environment.SystemDirectory, "icuuc.dll")))
                throw new InvalidOperationException("此版本需要支持系统 ICU 的 64 位 Windows。系统缺少 icuuc.dll，请更新 Windows 后再安装；不要删除配置或下载来源不明的 DLL。");
        }

        [DataContract]
        private sealed class UpdateRequest
        {
            [DataMember(Name = "schema", IsRequired = true)] public int Schema;
            [DataMember(Name = "product", IsRequired = true)] public string Product;
            [DataMember(Name = "from_version", IsRequired = true)] public string FromVersion;
            [DataMember(Name = "to_version", IsRequired = true)] public string ToVersion;
            [DataMember(Name = "target", IsRequired = true)] public string Target;
            [DataMember(Name = "setup_sha256", IsRequired = true)] public string SetupSha256;
            [DataMember(Name = "notes", IsRequired = true)] public string Notes;
            [DataMember(Name = "client_pid", IsRequired = true)] public int ClientPid;
        }

        [DataContract]
        private sealed class UpdateReceipt
        {
            [DataMember(Name = "from_version")] public string FromVersion;
            [DataMember(Name = "to_version")] public string ToVersion;
            [DataMember(Name = "notes")] public string Notes;
        }

        private static bool SamePath(string left, string right)
        {
            return String.Equals(left, right, StringComparison.OrdinalIgnoreCase);
        }

        private static void RequireRegisteredUpdateTarget(string target, InstallChannel channel, string profile,
            IUninstallRegistrationStore registration)
        {
            string registered = RegisteredRoot(channel.ProductId, registration);
            if (registered == null || SamePath(registered.TrimEnd('\\'), target.TrimEnd('\\'))) return;
            var owner = SetupCore.InspectOwnedInstallation(registered, channel.ProductId, profile);
            SetupReleaseVersion.RequireNotOlder(owner.Version, BuildIdentity.Version);
            throw new InvalidDataException("当前运行的 FilesMate 与已登记的安装目录不一致。请从已登记的安装启动更新。");
        }

        private static void WaitForDesktopApproval(string stage, string target, int clientPid, long clientStarted)
        {
            string ready = Path.Combine(stage, "ready");
            string proceed = Path.Combine(stage, "proceed");
            string cancel = Path.Combine(stage, "cancel");
            SetupCore.EnsureNoReparsePointsInExistingPath(ready);
            using (new FileStream(ready, FileMode.CreateNew, FileAccess.Write, FileShare.Read)) {}
            var wait = Stopwatch.StartNew();
            long lastCheck = -1000;
            while (wait.Elapsed < TimeSpan.FromMinutes(15))
            {
                if (File.Exists(cancel)) throw new OperationCanceledException();
                if (File.Exists(proceed))
                {
                    SetupCore.EnsureNoReparsePointsInExistingPath(proceed);
                    return;
                }
                if (wait.ElapsedMilliseconds - lastCheck >= 1000)
                {
                    lastCheck = wait.ElapsedMilliseconds;
                    var image = InstallDiscovery.ReadRunningInstallImage(clientPid, target, false);
                    if (image == null || image.Started != clientStarted) throw new OperationCanceledException();
                }
                Thread.Sleep(100);
            }
            throw new IOException("等待 FilesMate 完成当前操作超时。请稍后重新更新。");
        }

        private static void PublishUpdateReceipt(string updates, UpdateRequest request)
        {
            string path = Path.Combine(updates, "applied.json");
            string temp = Path.Combine(updates, "receipt-" + Guid.NewGuid().ToString("N") + ".tmp");
            SetupCore.EnsureNoReparsePointsInExistingPath(path);
            try
            {
                using (var stream = new FileStream(temp, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                {
                    var receipt = new UpdateReceipt { FromVersion = request.FromVersion, ToVersion = request.ToVersion, Notes = request.Notes };
                    new DataContractJsonSerializer(typeof(UpdateReceipt)).WriteObject(stream, receipt);
                    stream.Flush(true);
                }
                if (File.Exists(path)) File.Replace(temp, path, null);
                else File.Move(temp, path);
            }
            finally { if (File.Exists(temp)) File.Delete(temp); }
        }

        private static void PublishManualUpgradeReceipt(string profile, string previousVersion)
        {
            if (String.IsNullOrEmpty(previousVersion) || previousVersion == BuildIdentity.Version) return;
            string updates = Path.Combine(profile, "data", "updates-v1");
            try
            {
                SetupCore.EnsureNoReparsePointsInExistingPath(updates);
                Directory.CreateDirectory(updates);
                PublishUpdateReceipt(updates, new UpdateRequest {
                    FromVersion = previousVersion,
                    ToVersion = BuildIdentity.Version,
                    Notes = String.Empty
                });
            }
            catch (IOException error) { Trace.TraceWarning("Update receipt: {0}", error.Message); }
            catch (UnauthorizedAccessException error) { Trace.TraceWarning("Update receipt: {0}", error.Message); }
            catch (InvalidDataException error) { Trace.TraceWarning("Update receipt: {0}", error.Message); }
        }

        private static void TryReopenPrevious(string target, string product, string profile, string version)
        {
            try
            {
                var marker = SetupCore.InspectOwnedInstallation(target, product, profile);
                if (marker.Version != version) return;
                InstallDiscovery.RequireClosedProcesses(target, marker.Files.Select(f => f.Path));
                string exe = Path.Combine(target, "filesmate-rust.exe");
                if (File.Exists(exe)) Process.Start(new ProcessStartInfo(exe) { WorkingDirectory = target, UseShellExecute = false });
            }
            catch (Exception error) { Trace.WriteLine(error); }
        }

        private static bool RunInAppUpdate(string path, string setupExe, string local,
            string programs, IUninstallRegistrationStore registration, Action<string, string> reopen, bool showProgress,
            string unpackedPayload=null)
        {
            var channel = InstallChannel.ForProduct(BuildIdentity.ProductId);
            string profile = channel.ProfilePath(local);
            string updates = Path.Combine(profile, "data", "updates-v1");
            if (String.IsNullOrEmpty(path) || !Path.IsPathRooted(path)) throw new InvalidDataException("更新请求需要绝对路径。");
            string requestPath = Path.GetFullPath(path);
            string stage = Path.GetDirectoryName(requestPath);
            if (stage == null || !SamePath(Path.GetDirectoryName(stage), updates) ||
                !Regex.IsMatch(Path.GetFileName(stage), @"\Astage-[0-9a-f]{32}\z") ||
                !SamePath(Path.GetFileName(requestPath), "request.json") ||
                !SamePath(Path.GetFullPath(setupExe), Path.Combine(stage, "setup.exe")))
                throw new InvalidDataException("更新请求不属于 FilesMate 的本地暂存目录。");
            SetupCore.EnsureNoReparsePointsInExistingPath(requestPath);
            SetupCore.EnsureNoReparsePointsInExistingPath(setupExe);
            UpdateRequest request;
            using (var stream = new FileStream(requestPath, FileMode.Open, FileAccess.Read, FileShare.Read))
            {
                if (stream.Length > 65536) throw new InvalidDataException("更新请求过大。");
                request = (UpdateRequest)new DataContractJsonSerializer(typeof(UpdateRequest)).ReadObject(stream);
            }
            if (request == null || request.Schema != 1 || request.Product != channel.ProductId ||
                request.ToVersion != BuildIdentity.Version || String.IsNullOrEmpty(request.Target) ||
                !Path.IsPathRooted(request.Target) || request.ClientPid <= 0 ||
                request.Notes == null || Encoding.UTF8.GetByteCount(request.Notes) > 16384 ||
                !Regex.IsMatch(request.SetupSha256 ?? "", @"\A[0-9a-f]{64}\z") ||
                !String.Equals(SetupCore.Sha256File(setupExe), request.SetupSha256, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("安装包与更新请求不匹配。");
            SetupReleaseVersion.RequireAutomaticUpgrade(request.FromVersion, BuildIdentity.Version);

            string target = Path.GetFullPath(request.Target);
            string sourceExe = Path.Combine(target, "filesmate-rust.exe");
            if (!SamePath(target, request.Target) || !InstallDiscovery.IsInstallProcessPath(target, sourceExe))
                throw new InvalidDataException("更新请求的安装目录无效。");
            RequireRegisteredUpdateTarget(target, channel, profile, registration);
            var image = InstallDiscovery.ReadRunningInstallImage(request.ClientPid, target, true);
            if (image == null || !SamePath(image.Path, sourceExe) || image.UserSid != WindowsIdentity.GetCurrent().User.Value)
                throw new InvalidDataException("找不到发起更新的 FilesMate 实例。");
            var prior = RequireQualifiedOld(target, channel.ProductId, profile);
            if (prior.Version != request.FromVersion) throw new InvalidDataException("当前安装版本已变化，请重新检查更新。");

            bool closeStarted = false;
            Func<string> install = () => InstallPayload(target, prepareReplacement: () => {
                WaitForDesktopApproval(stage, target, request.ClientPid, image.Started);
                RequireRegisteredUpdateTarget(target, channel, profile, registration);
                var current = RequireQualifiedOld(target, channel.ProductId, profile);
                if (current.Version != request.FromVersion || current.ManifestSha256 != prior.ManifestSha256)
                    throw new InvalidDataException("等待期间安装已变化，请重新检查更新。");
                closeStarted = true;
                new WindowsGracefulProcessAccess(target, current).Run();
            }, localOverride: local, programsOverride: programs, registrationStore: registration,
                unpackedPayload: unpackedPayload);

            string retainedProfile;
            try { retainedProfile = showProgress ? InstallWithProgress(install) : install(); }
            catch (OperationCanceledException) { return false; }
            catch
            {
                if (closeStarted) TryReopenPrevious(target, channel.ProductId, profile, request.FromVersion);
                throw;
            }

            Exception receiptError = null;
            try { PublishUpdateReceipt(updates, request); }
            catch (Exception error) { receiptError = error; }
            reopen(target, retainedProfile);
            if (receiptError != null)
            {
                if (!showProgress) throw new IOException("更新完成，但无法写入更新日志。", receiptError);
                MessageBox.Show("FilesMate 已更新，但无法保存更新日志。\r\n" + receiptError.Message,
                    "FilesMate 更新", MessageBoxButtons.OK, MessageBoxIcon.Warning);
            }
            return true;
        }

        private static OwnerMarker RequireQualifiedOld(string root,string product,string profile) {
            var owner=SetupCore.InspectOwnedInstallation(root,product,profile);
            SetupReleaseVersion.RequireNotOlder(owner.Version, BuildIdentity.Version);
            string expectedTable;
            string expectedInstalledTable=null;
            string[] additionalTables = null;
            bool hasTrayExit = false;
            if (owner.Version == BuildIdentity.Version) {
                var manifest = SetupCore.VerifyManifest(ReadResource("FilesMate.Setup.PackageManifest.json"),
                    BuildIdentity.ManifestSha256, product);
                if (manifest.Version != owner.Version)
                    throw new InvalidDataException("The package version does not match this Setup build.");
                var files = manifest.Files.Select(file => new OwnedFile { Path = file.Path, Sha256 = file.Sha256 }).ToList();
                expectedTable = FileTableSha256(files);
                files.Add(new OwnedFile {
                    Path = UninstallRelativePath,
                    Sha256 = SetupCore.Sha256(ReadResource("FilesMate.Setup.Uninstall.ps1"))
                });
                expectedInstalledTable = FileTableSha256(files);
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261120.prod36-importfix01")expectedTable="77714659166f6f33c96c2dc760095c55b1a5efcc9a21118b4b045f7893d3f6dc";
            else if(owner.Version=="0.1.0-test-beta.20261123.body64")expectedTable="932a312ff68d223f946757b9e5fbf62afb9b543dcfcf029b33ae1d79a45159a7";
            else if(owner.Version=="0.1.0-test-beta.20261123.delete65")expectedTable="bdacf131dea6deb4a112ea0741ec41ba6fc68e2a9ec8bda7cde885d9ea8efbb1";
            // Published payloads add the embedded uninstall script to the
            // installation's owned table. Qualify those exact final tables too.
            else if(owner.Version=="0.1.0-test-beta.20261125.menu121-pin124") {
                expectedTable="d4bc50782c91646cb4fede1845e5c72f07b0c882fc1e8a8e020d4d6f5f2e7c05";
                expectedInstalledTable="d8473f8c7214e110df504dc3d6f947809f0a1518b8ec6a719de1607d24e03b8e";
            }
            else if(owner.Version=="0.1.0-test-beta.20261125.search-card-date126") {
                expectedTable="d1f07fb0e5fa54b56cd9d73d9b1b925716c753da577dc652c457a1ae427da576";
                expectedInstalledTable="dece45e04280c4421978fb0ecf8dc9e8f2374824b59788fbb2850c6e6f29a138";
            }
            else if(owner.Version=="0.1.0-test-beta.20261125.polish127") {
                expectedTable="9258993caf857545352f162c15e9f9eb85cdb468734a9aa6d888548840f16639";
                expectedInstalledTable="97babb7a68e6a13aa0f8a68dafc1e4c1b55f5ef5de5029cf94030adc76f02bd0";
            }
            else if(owner.Version=="0.1.0-test-beta.20261125.polish131") {
                expectedTable="ef537f1cbe9f6129a5aa8b87113bdea7b5e242c4d41100e8f3d9bc390fbd9a9f";
                expectedInstalledTable="047a20306cf504644e01b864f9607c6303ca40a95c2831faec72800b04c863b0";
            }
            else if(owner.Version=="0.1.0-test-beta.20261125.polish132") {
                expectedTable="5ba3730afd731b4358043c12aaa32640ba016e26fdc29a02efc6842fb0833042";
                expectedInstalledTable="3ae34c76778c25bdd2c374f2c1f9c724f4e7e9ff67057b925ff65ee41e42033e";
            }
            else if(owner.Version=="0.1.0-test-beta.20261125.polish133") {
                expectedTable="0b53f58b737677387bff81e6eabe01413257a8f9dc27e425bd40f3c2501e941f";
                expectedInstalledTable="f512152bfe5fd9ea9a12950e16da49e1fb0bbe54afca6c2becaff79fe4647e9e";
            }
            else if(owner.Version=="0.1.0-test-beta.20261125.polish134") {
                expectedTable="0b53f58b737677387bff81e6eabe01413257a8f9dc27e425bd40f3c2501e941f";
                expectedInstalledTable="f512152bfe5fd9ea9a12950e16da49e1fb0bbe54afca6c2becaff79fe4647e9e";
            }
            else if(owner.Version=="0.1.0-test-beta.20261125.polish135") {
                expectedTable="8eef68334ad29125438a130ed607c36e064978313d29bda0e4caa75e732a99d1";
                expectedInstalledTable="30d91a031ab2b6b4da91e40b32eb94fb1cfcb8719c95a0a14d68734515d0086b";
            }
            else if(owner.Version=="0.1.0-test-beta.20261125.polish136") {
                expectedTable="b0e97c1733a2b91924750d6d239ded2be50015a8f44bca0368f8cf3ec48fcba6";
                expectedInstalledTable="77f07fbe63e3d1428a09022431f74878c4aba36df30a5e40cbba5c7ec9fee75e";
            }
            else if(owner.Version=="0.1.0-test-beta.20261125.polish137") {
                expectedTable="588b5905c258244c446efe362a532ceeb44fc6276de195824def8a78f780a772";
                expectedInstalledTable="518ff390b21baefa9822d70b791830b0b6fa106567daf07fd9123dfe893eef1b";
            }
            else if(owner.Version=="0.1.0-test-beta.20261125.polish138") {
                expectedTable="eedc2e4c6020b8d04ca9cd821efeee7a51c27dc44cd160fc53eb8eae4bee79a6";
                expectedInstalledTable="385113db6091d5d5128734864b347e1c033267e6e93755b1e0b43483f7d29109";
            }
            else if(owner.Version=="0.1.0-test-beta.20261125.polish139") {
                expectedTable="40f7a4e2caabfa5cb26714f4858f86b623d613154eb1ef9918fc18a0bdfe3369";
                expectedInstalledTable="775af3b6bb3f1e8b86a849cd84feb22c25a1606295fe8449a43491e03f61b99d";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish140") {
                expectedTable="309795b6ae179371b15f71a140f368e9422961a0aa286f2af1d3a97dd123662e";
                expectedInstalledTable="006a44fbc6b48bec98be9eb3bb844b596b8218bb6233c93ee66038c4c204e7d7";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish141") {
                expectedTable="1e313e3c32c8a0efe3e756da6eef02fcd1c2a431c9c1cc37f1daec525ec8440b";
                expectedInstalledTable="516cd92330d5beefe33e5139ddcebb0e6fcb8983b7dec85222cd2cfc21c22a31";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish142") {
                expectedTable="72a5f4a6e72213a792e989a2077458fe98915ed69a14685240ec1162edc0f79f";
                expectedInstalledTable="97a8608cae6b209c5bf437a8f7861962c55f6de6dc33a6d02d01ed9e0b7db413";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish143") {
                expectedTable="f095176c48291d1f66904e2621339bec2d79f9294aaab75bf808f1cf3a768fda";
                expectedInstalledTable="43927557945b7cce9253257f2b5833bf469ad794eae6148bd2f87723e8008b91";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish144") {
                expectedTable="3fdc82f70ac649211e40c2c95f6a2f61827dc3d31a9c79032824871914632d05";
                expectedInstalledTable="5715923ec951448cd73cec9d8d6e840c52f252477b2c090046290dbaf2dca34f";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish145") {
                expectedTable="ccb3eacfe48a575e4830170b0be228cc60f22921e5f644ba9dfb74001562f631";
                expectedInstalledTable="b4258ce3d8dcb739feb095bc4e8568374e106dbc93724efc91d3881e2208bbb4";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish146") {
                expectedTable="ba5cfb3620692ee81d638c700cbf91ff3ae61e525f3bac3654d77d614b86e45c";
                expectedInstalledTable="bc72454391354f2e709b9a0bcf9385c8719b7c900ebf9d0b564f448b9d88cee5";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish147") {
                expectedTable="20cd3d070d80dc281dcfc0cb20f61d1581fea8eef58eba9be024d81ff6492f1a";
                expectedInstalledTable="a0ca639d1dec076aa73cf0d73e88d577a1ad5a8de3d85411bfb12280e5102121";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish148") {
                expectedTable="7e869aae007547c385391af6485212d8c7ca92dc423efc41fdbccb74583d6fdf";
                expectedInstalledTable="a9fd08cd09e23217b5d8a72eeac2328ed39223e7636302d5c5db7c61af234ac3";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish149") {
                expectedTable="c736a525e0fd6bc2216dc790c5cd2e89c931a9be2f4db66d7f2a9c3629c6f0ff";
                expectedInstalledTable="766e2681fcc5ad3328a04d21d9e13760d41d18f26b11d01492d3a59f100fa976";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish150") {
                expectedTable="54f307ad50c043fdc116dab0ac3e14a8d27b774bc85996922a154161c7c21630";
                expectedInstalledTable="02be866ac00ab5ba6f667269b292a62a1541bf2c94776c21cca6661455fd1fd9";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish151") {
                expectedTable="02c1090218d77d7382e8e99410944ca3055850eb60cb8f598632d4ad18be80fc";
                expectedInstalledTable="dbe1d50da1fc312db159841988a6999251cbcc63de676441bbb672712b8a859a";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish152") {
                expectedTable="7df328d480cda75261bb65c35f5ab77723ab03e29dd403e5840c33691082139a";
                expectedInstalledTable="4c8e599f7adbfd267ba79688eec15852d412223e44f52e15cb9b6642c00085c6";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish153") {
                expectedTable="5404561a3a1b6bce917c4ed62f4a11f95fcb9929aa242497f1790796973370a7";
                expectedInstalledTable="9162645fe4b573dc7c05654ae6d5ddc35169e5c158e8b85e32251dc429d43416";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish154") {
                expectedTable="9ce37f2daaf5b06c93afdccdee552e85239bd91ba48c2aea9412e56b67797a8a";
                expectedInstalledTable="8f1dfa80cfb9f782d36b9cb46554b9c0d2d5586fc8c9dbb764cb01d1799b84fe";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish155") {
                expectedTable="ab9ee1249ac5ce52dd759c98fa02ee3f7e69df8074c3808ab0f935d599511601";
                expectedInstalledTable="1f0d2d56edc75e2ec0e56ba81ffc36a0fc7fb6b63ebf5c23e767ae570f79311b";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish156") {
                expectedTable="fcebd82c681ea4a8a7e2cec0aac14c7701658f7ea9fa33d219f52e8daa995d51";
                expectedInstalledTable="cb8e0d1e6d41cd4b456908cd49e04c2b6b6af7b0000122ec220f6d9312b153ca";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish157") {
                expectedTable="8ad02e1db77b37536d72e0e5ed36e50ed70f7904b34b1a05412d44b58fa9db45";
                expectedInstalledTable="8f4a35d43c5c92fe28490b4521f920a51eb6db2ceefad3d69cc0ddd98b0cd2e2";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish159") {
                expectedTable="5cdfda66db66ad9cb38eefb17e76dc57a6cd14627d7749195d428e6007ec13b4";
                expectedInstalledTable="343bf2d118161fbe5c220c473ca3f81a2880caa032bf5e06cec3bf7bdb32ab23";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish160") {
                expectedTable="bd44e38276f222641544f62fc48bc309b008056bab2ae988f7b32bad4b3f0eca";
                expectedInstalledTable="b41f305cd676e8bf61498804dae9a31a69e88aa9df1007a387e2db544cf9cba4";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish161") {
                expectedTable="3c6bb74c5119d5e1d7656d9b271782fde6710c5e544b07454443294776a0c222";
                expectedInstalledTable="2377a63259bf9fec72442037c830ad61d72a2e373da8a71fc4387bc4639dae78";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish162") {
                expectedTable="423dab89a73ac9f81dade0ec849a4e22c0164528ddec9ea37425df0289f6b178";
                expectedInstalledTable="f518f655c5daf44b3b2d93e9b7db5192ebb2123187ed11992825a083379c9e04";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish165") {
                expectedTable="1e1b028c8e4c04fed58791607cfaf7add65872a0465d6d259a7b47abf5026399";
                expectedInstalledTable="8b7d9a8c86417d831a1e1d92535d083593c0e9cb3b2f805fca65e3c7ba993af2";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish166") {
                expectedTable="6b74e85c8173ae682d9d2df6d0c8b5ecb6bd60f5e90c555c57c4c3ace8068020";
                expectedInstalledTable="46f97e1fa7ecf37993e5980494483f73de948b2e827f8aef47b958a86ee8e25b";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish167") {
                expectedTable="2c1c5e90aaa37669e5f80165b4e4a06d32b68ac4ebd5a9a852627bbfb4d6b725";
                expectedInstalledTable="537302cf385cf453aaa5fafe34995b90b19fff40dbcc7b510a53d8f78f6d3b51";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish168") {
                expectedTable="44de1feccb4b0be70d651ba0c7d0f09d7efa79281324a8e2fc6e75164c7eb88e";
                expectedInstalledTable="bea4a9e082714100e08afcf1e8bab67dc753d28344c926430026c8566dae9df3";
            }
            else if(owner.Version=="0.1.0-test-beta.20261126.polish169") {
                expectedTable="26dc12029549ccf91358f73717d3137b688ff39e47b63067487cdecdb6636827";
                expectedInstalledTable="f55884597765ef088212a98a7de6bb5c3bc9f641b4b9d753f01a18ba87d14513";
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish170") {
                expectedTable="98b4757ebe2c0796ca42939436fc41d7def232d14da9ffb55937f4883f110a4b";
                expectedInstalledTable="2ee9b66c82d75ab4c3dafb86d3f9e1260ad1cda1bc1812de5d2c2f739f24a4a1";
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish171") {
                expectedTable="98ab8c690620bfaa79c6bc74ec7e5fa92ad77640f2b0af58eba71db49d24b400";
                expectedInstalledTable="a0d9a97b212874cf07270d656b99582b3f370777b9b72e534d21453689c2dbfd";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish172") {
                expectedTable="71d54519e0c3b9422a6d6ec13068355e51fcefb833b0acd922e4f49e04aefa27";
                expectedInstalledTable="fb129b64a73f5a8f6ef2068cf631ec8e5c6b1d6bc88c6fc12500b260c988083c";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish173") {
                expectedTable="3f6e4423ce7def786e1bd56b28c7b18546a6059d9a293a56385c392655d1eeef";
                expectedInstalledTable="4d2d0dd6f86de0fba337bf1ac26a714e0958415741f25babccbb4e69963796fc";
                // The first review package shipped before the attribution files were refreshed.
                // Both its packaged and installed inventories were verified against the original files.
                additionalTables = new[] {
                    "4f77aa97eea0f4fd41292bd674d20b418fe54c9d72f0a48c49b4d2c0fca5eb5b",
                    "cd67a24d0437f2afb32d2e98fa313858b2f7cb83ecb57516ade9d50c175a9288"
                };
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish174") {
                expectedTable="56742db1621b4df5e4478fe3051343ccd3dcbe96e4a170d21e07cc66d8d73c34";
                expectedInstalledTable="9d67644f5278b838a827bda21962c3566d3634d6bf21d3db315bec36ed862367";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish175") {
                expectedTable="45871a84771b7676f81cff0ea8ae9af2b49055001a4b622fa07d7d56df279caf";
                expectedInstalledTable="ace3dae567c929fd9a2b3cd70e8832c39916788f3eb007f48316e9b16594dde1";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish176") {
                expectedTable="6ef3ce9b5028f5c31b99ed16d6ad82018c0703cdcd0922675118b87e538c9ec2";
                expectedInstalledTable="bbc70374529435932dc47a39a5d1a38a66ad72cabc57fb30571d285451ec9c2c";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish177") {
                expectedTable="f99258eaaf6eb2bcab8dfef5f55ef9c1674fbe7283e16603539591e5bef2de36";
                expectedInstalledTable="f6c05bee6a1422ecaa6d6a0fb6a924977cb669e264f332a7f94c2736e8984088";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish178") {
                expectedTable="e90204201e61ca55e947eb1443b41673963ec4c364dd39a1580e7f6e86be8810";
                expectedInstalledTable="b26d42568e3abbf26052d7fd85ed14840ce89b1f19542bea1cb54c297b4c0982";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish179") {
                expectedTable="d2c93906faeb205ec49d4b2463427cdc1c745aa6b02df805c3ad0cb97e170353";
                expectedInstalledTable="01964f419eded29572f267a456bf4b45f5a6a2b813af09de54854e8de29fcb2e";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish180") {
                expectedTable="88ffb8bebaea6e9ea31f3cce47b2a93dc77ea88b039136a449b1b99d68e0f4b2";
                expectedInstalledTable="436dad532489a2afdef72ca0504850e8fb99206cb7d91edd763fab57c6d68233";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish181") {
                expectedTable="b6d72b2e6d9eb8d6567e2af0466b320b77ab0c3450580642ea797ece90c12390";
                expectedInstalledTable="373acba3cb34dd799228519c6323201778441871263d3be71f95ac07ef1f83a1";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish182") {
                expectedTable="b864a11cf48bed158f95603bb9c95d568f540fb83d343760b94c8a18f097a3bc";
                expectedInstalledTable="32edd3c4a9ab29a394d29ab3c39acabdf28bf9841670c60978f1d8f932e72341";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261127.polish183") {
                expectedTable="d7519681e6d5f19159bb0a2b7f04ab034c49f725e0651b2a4d0b593eb6e8ba25";
                expectedInstalledTable="45419fae981d9b29878639bb1ba59105f680a9c919fbddf5af43fc8af5dbbba5";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish189") {
                expectedTable="6ef0984ecd6a7f15c9a1e6e0e1a213eb45fca3aeb0f7496f8ea27f9cdd488a23";
                expectedInstalledTable="11d43c4db171bb631a837e6f5b6810bed3d2aecdca66af6bc73cbd6e11be5ae7";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish190") {
                expectedTable="6f165d94d953461750159b037e85336e08c7c43d5ccb1d6504c9865b8b3e83b2";
                expectedInstalledTable="574463ef40ef52104ac702758d8a631b4353d83a729c6435ecec38af0e8aee4d";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish191") {
                expectedTable="76c08bb40b16ebafdc77afaaff9fa56813d4d1a0fec0bcd07a0fdbd54c4f3389";
                expectedInstalledTable="a9afe66ef51ea433d3c6ec1259208c14fa3744f537316b211a9393f4e52a139f";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish192") {
                expectedTable="1601541cc6e3e46ca566e6b8c1d1fdd0f63b7aed9a58608d6b5a0d53d2f61767";
                expectedInstalledTable="44cbc7deb48d52b62eae7b6030c919700276b0baae683500dc45b89fae66a22c";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish193") {
                expectedTable="790cdb062f92a7f80ff8151001e5b439a39976289d7aba7841b6f8918c7db46b";
                expectedInstalledTable="3b63bac7fb48e949e0bfba94657ed5d374994632cd2d9e1fcf48e4cb429991aa";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish194") {
                expectedTable="6c6608be5a327446cc2e37ad7c1e6f9fc336881678dda2d34eab1bd5a9cf4f43";
                expectedInstalledTable="333a40ac5896aed7254f5892ffc562bb5a6df80e0a4c784734bbbd61706f1cf4";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish195") {
                expectedTable="08a74058e8973a2631be47a20fcc452687b6411e09b9964465ecbd828e9f4f99";
                expectedInstalledTable="62558138643c869d4afcff807dc8e2e55a8b8c01b9763a01183835772db78a46";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish196") {
                expectedTable="3113da48bdd807179d44ed50438516e4bfbcdd98c51a8d4977b0cd31111751cb";
                expectedInstalledTable="befb921663441162aeb7a234b5af3d4e7cec9a08b26fa68abdcc67e8dba04c6a";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish197") {
                expectedTable="2ee8f2999152d95e39e4b8f79e46b0a5082e3da2f176e4bfb1f73ad7d66fc382";
                expectedInstalledTable="8968657742458d64128c3dc972b0ddbe22b507cb704a77900d35b7fe8cb47a0a";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish199") {
                expectedTable="2e28ac30a344168cf1a3124c173fb6efa9b68f56daf1850f43e077a1c51dfcfe";
                expectedInstalledTable="2da0bc42f75d6f5f3c76259231aaab84b157162ed8dbfe339ab81e327548c05b";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish200") {
                expectedTable="f5c71272f4b8110f6cd652724695da7856b95da4573b29866ced1b2382949e33";
                expectedInstalledTable="63cabe5770911dada2a2cad5f1d1fdbe92b3aa4250d55a62ca758c2892601d56";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261128.polish201") {
                expectedTable="f01a0a1557cf8c227933b1aa78c8f717fa8f393ab6aadae0432f9cc20176fc5f";
                expectedInstalledTable="df44ebdcf5bd1050dc7f6b1557cc8a44059d519f9179b445ef3af19aa82ffe6d";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish202") {
                expectedTable="ee63aa75c51faf0a1427783719610ea218cd1be1f03c1009fbfbb66843d6ffc7";
                expectedInstalledTable="ab350a64e752ffcfe47bc9c9d27846f5378b5f35f5c2ca819b13ad3b0f01e21b";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish203") {
                expectedTable="cb8659fab25a2f5f27cf47cec99ab515d07b9e818529dddc09bdf2a5dd4e7ea0";
                expectedInstalledTable="ae58e5ff9946b892a0d7c5ce0e2bd318be51c16746157e70a95557883856c067";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish204") {
                expectedTable="fce6f9acb9451cde45f9259fbf06348ea932aaf2f3cf807032b6de794cc9970a";
                expectedInstalledTable="a3f77d9c4a407c4dbfc79cfc4141efbc89116ed71fe193c14f20284228b5ca1d";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish205") {
                expectedTable="38f40b34c9802a7a31dd2a418c6510f96fd6c93dc80c2d30c3efa87d7724cdd8";
                expectedInstalledTable="5ac21aa0b454e0a598241a3f6d3796beca862e4ec02366879d6d1f5ad6fe9da9";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish206") {
                expectedTable="1e0b1ba1a0dceb703c4e6a1276ec61ef241ae34ae176cb9f0ca635daca791cf0";
                expectedInstalledTable="ceddf081cf3db8f06376c1edf75fc71cffd1ac4882bc1f141bb6c0d8e813e3fc";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish207") {
                expectedTable="d1620f7caeb668d73c102d8fbd3c1217f8ccd14bf792a90684098d76347a0cc0";
                expectedInstalledTable="5269d725a406fde70c276c7b3065971524e4193301a1e4e1b81038bb729e6940";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish208") {
                expectedTable="6935f7b1d79f06e39e19606118f9de4c35506eca20db42b8239a13ee831c3425";
                expectedInstalledTable="5187a703d812534f6e1498c5e75cb96111088f5c8582e063338173ffdc223767";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish209") {
                expectedTable="b9afa932cf976b7073937dd746757bd5649e91b8f66e5c9a0c130fb31c5405e2";
                expectedInstalledTable="0b22e28fa8e262fc3cbc0e44a907b23a16038cd90222bc3cf2cf31a4520eac5d";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish211") {
                expectedTable="5b37487d331e8c2ca181d1203b9385d3d2e214d0c374bde0b6967a5e4eabb617";
                expectedInstalledTable="c4e2e8a3de5d9e491f0c63caae1fb17799fa1d1ff17550761e8a848833f18831";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish213") {
                expectedTable="80b5b0353f9470dfbb4a0eff4ab9b43cac7d31316c0d9d7e330dd409bf320eb6";
                expectedInstalledTable="bf81f02f4c49f6e9eff6e608a52d27e5838352eb6182300a489f9081eadf1d9d";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish214") {
                expectedTable="6e79f6c338dcc11f15aa43eff711f10a94bb79ed5310a440f0bdc96d5298dd99";
                expectedInstalledTable="6b15c6de3add1ff1e1e90ca3d04ad7f6740182736028c5cf2915696cedff1148";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish215") {
                expectedTable="c8c99ae3d67eda9d14f2696adca5d5fc2a6ec845ddf280e442bbcbd07b7accdc";
                expectedInstalledTable="98d9b6f18788e263f12d374698f5d5636b854cf160a8bc7e2eebfe00b0faa650";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish216") {
                expectedTable="49cd280a7e32b87318890fb070336071ec848da375a37381ecec2f6c7915f0aa";
                expectedInstalledTable="ea3dfe3cbae295fed4af0154081cfd99c1ca6eab8b14ab9cb7ae22a912c6330f";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish217") {
                expectedTable="b7f0733d99c34fa24a866b5ec2986fd858e6ea57c2d140662f67843d338975bf";
                expectedInstalledTable="83f6661ea837503c5b46004f652237d673161dfb7d77c72b0e8f4f70a2a33981";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish218") {
                expectedTable="7fac7cfcbf525ca9a7703704443d3936d67d8a4bae2a95433b73fb11d1f11c38";
                expectedInstalledTable="3a334a09ac3f14a74ca633bbd961e2b7f79cd1ef61f103c9b55a1939c3009dd4";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish219") {
                expectedTable="ffa68bf8f391c8c7c8c0e7f5a2b2b1aeed94fffb35db69d069717518a7038e96";
                expectedInstalledTable="5d5087fb4e1d1b4bee4aab65d685d6d01861d17e141320797e06fb68f78a3996";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261129.polish220") {
                expectedTable="1a32f5ec2de71da0657f2fcaed715c6177f2fb56b02bb3ed68f68cbb08e5b16f";
                expectedInstalledTable="1451112be814714390b4595e62c727dfccb614a21d2857ef6274e980cc93a27d";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish221") {
                expectedTable="da5d590d6dc4026713e06edb13fb93a673a1323f263d1cdc30e743b4b0d194d8";
                expectedInstalledTable="57cf0ea0ff04512a5193b4387c98f93deb3541900d6b5eba4dc38891b20f8a32";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish222") {
                expectedTable="a9254c8fa1b53d1f78055cc6d25dcd72d30961b08d02c55b36205b179428e5d1";
                expectedInstalledTable="1dc2086539e57ee81ef8460688f16a8a229e2decde407d63d21019734d5a01e8";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish223") {
                expectedTable="ad7280118bd8c46e0e9528306b1557c6e5af5b50d7f0c40bb80d30f403b9dd93";
                expectedInstalledTable="e100db54eec25a15455a478d990afb2f6c9ffbb995e874432b785348eb484330";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish224") {
                expectedTable="8e4490d2e641ddf76444e18c90b0cd49b0011f862490be10adfe9f01929eaa7d";
                expectedInstalledTable="37d27886a6bab3cd072dc92bc0d5b79c586ae5f06614bfd3ebb718c0a6f84ac9";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish225") {
                expectedTable="8c0ef9443b55c2c87313ee2a80057538a762b0ec75145af4e19a211be73072ad";
                expectedInstalledTable="385a760887fb63707bfc2991797c5206960e91fd2633be7731dc60447537f44a";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish226") {
                expectedTable="e7e1be5362d83ae65f318f355073dad085771145d71b00173c159bca4b68fbf6";
                expectedInstalledTable="d654176a193b09583c61eef058ed053f66ed4d8847cf7bacad655a0e1524b418";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish227") {
                expectedTable="287eeff5d9603e1c6952e3232bb610f74b036f4c87d2bb69fa969781d699f9fa";
                expectedInstalledTable="ef9dd140787e1bece2e9a25f3b25ef58754595a6580811fea8803d8dbcda5bf0";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish228") {
                expectedTable="1efa17b8b4ab84eb3125e8854749b5de7b2fc26f463e33ccf16ac0e60fa24595";
                expectedInstalledTable="49aed765e58f7b1fc479f80b9e1a14983e06b9c347333493c02ca478134d622c";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish231") {
                expectedTable="ee81f5a23aa9c9d007d71b6bde7f1427783b1c697cf3e0156a2b428f32f5e30a";
                expectedInstalledTable="abf1aae72bd8d3243580c714d5e369e30b908f4b662cedc28ce8130733db3954";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish232") {
                expectedTable="f124956f5422ec6edec80a6326d9d8ab5f67fcc59e34568a7e33a3720c07bb20";
                expectedInstalledTable="f94c3825507ebd88b428b2fa91226c6581c497dad4fe5e777921d214e1d60a77";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish233") {
                expectedTable="87b6afd28e6b57ce7c77a57edef95c201ada19c48ff153699c4da8774332905c";
                expectedInstalledTable="5957758ed6e1f92187dd4e632b7263af3a8c4e11adac286794e28a4fb85ba6dd";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish235") {
                expectedTable="4d89c6c09186e8b8fad677c6e502498f38c16d859e958a89464c1d413f3afbe9";
                expectedInstalledTable="9ef67b6d482b28d9cbabdf2bf6cdd1f4f304eaadf26341e5e35693185fedc280";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261130.polish236") {
                expectedTable="45656073009c6dd43f2fc68bd60f370ce6bbaf19b024ac125b75228f2df9e5bb";
                expectedInstalledTable="47ed504d3bd2437ab382bd7712f890e4fdd63c5b21d4e2cfe30a99862ea905aa";
                // GitHub Actions and the earlier local test build have distinct payloads.
                additionalTables = new[] {
                    "6a124dde08a66585289569a5896d97d099429ee77ef0c1aa913c074d7d4f60d4",
                    "622fbabcd1d1a3efed2ae0c18f96dc44913d11958d11e900ad4d0b1f0b53ea53"
                };
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish237") {
                expectedTable="0336fc72ca5296c1064c4413b1b693aa2226e17a13f484ac4c6a7e40458d28f0";
                expectedInstalledTable="5bc5fc9a9b19a587c24641684bf6112c8174cd2216e3705b992ae9666e2a4117";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish238") {
                expectedTable="a28b1fd50a16f8c70dc43d95603752bce4236abea815c69a456de5551ae4464b";
                expectedInstalledTable="79d79cd0d2764caa270e4b57016cd520015c82ba39d81fde3f52a60cbffcc32f";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish239") {
                expectedTable="fa53e7f8a67ba338e636f41d96df07691f4fac1235b1c8d65fdd8637168e90a7";
                expectedInstalledTable="efce6722cab7acb2310f8327b0574c6893d45d37349695088f27fd9bfe8115a2";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish240") {
                expectedTable="aff05fe911de3588a7083599ddb0ff79e6f928c5174f75e590e21036fde7239b";
                expectedInstalledTable="57194f1fb28e94cc9ae54e7519b7cf64a1703660b5d478ee51a7c2430c9af33b";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish241") {
                expectedTable="4f5150fc850465d8e11bbdf42882925c1df7cb5f03e6fa142efbb00aa4216743";
                expectedInstalledTable="3239ebf7cc06315d6dae6edebd5e985f33a4ab422c73fd1e13f9eaddb84030ff";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish242") {
                expectedTable="7ea2f01260ba2380ea41f0fbe71e80c77935a1e516346b504aac766426eb897f";
                expectedInstalledTable="5219ff8191dcf83c54910c5b549030b7d664a3ed4e95ba171f8b88b39505ed13";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish243") {
                expectedTable="adb8b0514fa1a82893984f3d55a8d86670d5f8a8c77e7b90d26b76358feb64c9";
                expectedInstalledTable="34d16049109d9ae12bd5016431e5174d54898125ff545a75797b593c8280507a";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish244") {
                expectedTable="c5ed9d79ad8bafedeca060236b78f8f0b866c8e29304f114dac1ee1c0a1df12d";
                expectedInstalledTable="5083e043113d50f87e74d5d32e1ad23f5c2986eb5c233f14d5f25a09ee081a1f";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish245") {
                expectedTable="b777239e5c992d68bcf58898eaa93e9c062c188a191c39d927b397c37ad230d6";
                expectedInstalledTable="cd646517e3bd0c7b1619eaeafdfca2bbdf92ea408c5c4aa0d536d887d714a301";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish246") {
                expectedTable="a0d6523c49dfc777cc474f1a86aa3f911f00c2fe567662edc059d37fb4d1f7be";
                expectedInstalledTable="df464396cc10839215a3226576b6804afae900ae2c9e9ce82dd539894dbf7bb0";
                // The accepted local test build has a different payload from the GitHub release.
                additionalTables = new[] {
                    "fcf6f618149fe7608250977f14ef3b9a2b1578b2c08f3b9b50d21fa463088b61",
                    "f1996d57d28c890273217ad56bfd7fb36bfe5fe08f0678f6a81b1bc1a9a6ee91"
                };
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish247") {
                expectedTable="b49ff5024e9349de52bdfa200cd5e3f05060415d33a2484ca847a2c3b8fbf9d2";
                expectedInstalledTable="64e0c233145cb3ba79b7b1a26d18498d33de98d3a8a71f3e0b27554dd5977c79";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish248") {
                expectedTable="f3760feb5bfb78f092c7f358c3f4d051bc6c18409d6b2718012ae5360de4f43a";
                expectedInstalledTable="3cb866e46d97ef490ac2bf3207a640d15d31197bb76ad138f28c71a74edbe09c";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish249") {
                expectedTable="061d936ffcc5b85beaa32b98be77ad093b933624c3f7ec54f9fd40345e369e2c";
                expectedInstalledTable="c5a90d2b98cd3359421ad012e65cde418f9ee884be9cf53d18600239a10c455a";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261201.polish250") {
                expectedTable="eb76ee072e5cd6af7a5b7110c6180ef7aee43274b30223680eac6870ae5c688b";
                expectedInstalledTable="eafd6d36bd97283e8d5a394b3d54271943a764316a65e4aa0b9f7007af3052f9";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish251") {
                expectedTable="39cf714b13d43c0f6e2448c88fca5affa82c57ac6b48d1d46df0da93748d7710";
                expectedInstalledTable="f8678c039f258a8ca02c64b9c2646999017578a5ac5d23afd6fab59f343a8b86";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish252") {
                expectedTable="295aab0f854768e92c0cd813d8aa46f381bf1f91dbeb45f8009beac6a22bd720";
                expectedInstalledTable="eff15cf2290f2f0b576c1652d0630f95861622d6e63618588011f7470174fc3e";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish253") {
                expectedTable="28611b42281a3fc59709a40dc9a76859949555f2c68ae740c97ddd0cde054db1";
                expectedInstalledTable="938d73f13067974ba38db531c9bb8bad8e411da37c2e45e94dc38154107ecbde";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish254") {
                expectedTable="d322fa03a6bf0e6abe16ce647551d377985e7280f06a927cb663314699e0e489";
                expectedInstalledTable="788db56fa6bd6bc5bdba4b8e88d4a50e9dc95d1ca3fa4f5cbad64947adc948be";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish255") {
                expectedTable="1a4329ec70594e34a15edce390a0d295c606571f4387d915665bc6d08b99889f";
                expectedInstalledTable="6bc3379d6642bfd1c4241296e8260631c562916bd2059517616ed2cc1f2da2e0";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish256") {
                expectedTable="dcbed0ef97a38ebda7f092dd67b906f8069f3ef09a3da8d840a6cd8747847936";
                expectedInstalledTable="ebecc2b4de4ce933ec880aa608238f48c6a15872fdf610d5b69652fcdcabb74c";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish257") {
                expectedTable="8dc1e35caf92e4af9bb59bc2f63738e8fc195da71b1073daefc2e6ee5eafc857";
                expectedInstalledTable="00eaa513674f083cccab1b7b9dab99330dfb7218994d8d75a489acd0d4e7776f";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish258") {
                expectedTable="16f07498fb69ba4c536c8425c0a63edf01e44c93853032b7077f73563e3eb8a1";
                expectedInstalledTable="0d3c93b9ccd57c309763581d4c642ab9d4161953ccd5bc4130908871413596db";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish259") {
                expectedTable="a6a1bb56089b4f63360715929319f77bd84ceeed2b29059585fe09c6b65f665c";
                expectedInstalledTable="daa9b52b34e637d20af1fcf8508f080504ed997867ed1ab8f2c24c3683a82eec";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish260") {
                expectedTable="a32303bdfa153961a0f89ee3547dacaa48927527f5a1b9b1680576232bbbae0c";
                expectedInstalledTable="712931edbadf6b434967a1174c39f0a914e9c9407ebd5eb3e1f920faa47eb979";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish261") {
                expectedTable="bb6f6a0af5103e574c80ac0de25f3cab4e5368186d5209fcf00530d66087d209";
                expectedInstalledTable="abdfcc54c8f035378ee46644056d5226e523e6c736b4351f4d9b74ac3ffdb132";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish262") {
                expectedTable="2666b4c5a2ae1e3bddd206b43b5cea3bb356f2da7f89b440dd290b3762bd59b3";
                expectedInstalledTable="f18096d7c61be09801f4d9c81474ab482e2735724c672b387bf35dea834a988d";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish263") {
                expectedTable="7709dc67a1c8d3f3c897bf91a038c6ef87814ab6d0126f74af5d8e27b968e0c7";
                expectedInstalledTable="30dc6e4319cb659d2092e2d40ad6fb1bd2e766921449ffd979779d85bfc8b42d";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish264") {
                expectedTable="2abcf50ee0d23a9bec8938aba6c6ea3242c325109cc5b88ec18eb5c5cd173d2b";
                expectedInstalledTable="27c3d8e51c6baf4c47a59a4c0d605a0f4b58e7571bd28d65d0cc667013a064de";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish265") {
                expectedTable="a0a347d7eb548b9cc1f8c32c6bf493503b86ea2d9dcb6914228963a9f8849738";
                expectedInstalledTable="cb0f20d77a854b232ef275eaf6aa7b3bbe28230960512a10245e600e39bd7606";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish266") {
                expectedTable="29192f0713ec231bcfe0fdbc3468d6fc5e1d5618977fc574e4db56527709a879";
                expectedInstalledTable="2566096fc607abe2db72c4e5df97568e022717362251bdef0cbd03354bb6520a";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish267") {
                expectedTable="1a0d2f132541dec95fd06f46b3b1a5254ab73760962bf09d6b95a93536b2d15d";
                expectedInstalledTable="422242a07905ecf098b7a77d7c2b980c6e7ca89798688b654291692438fe7f8c";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish268") {
                expectedTable="82509a81b398ab15c7f4e6c75aa2019c5ff04ebb4796312ce19001019ac0b926";
                expectedInstalledTable="82d19fac2c825d0d2f346ae1ada9c2fde7fdbc3fc4da449929e188568f9d5fcd";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish269") {
                expectedTable="4c53e91645c0a90fad99317cb81b229e85b5078b6f638dba2e622dbe0e62ffdf";
                expectedInstalledTable="de6ff4a5c8bf13ca7890eb4c72b85f494d8bb5293534d92b70547da8a1040600";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261202.polish270") {
                expectedTable="34888e14a55bd07b762154fb5bb66879a55be9bca6ba2ffb4ad5ceb83b0c4000";
                expectedInstalledTable="ac21cba1ff183eb029aa0f982d0808f2812df2c47efa4dd5f2e4c5d088e53773";
                additionalTables = new[] {
                    "162c935e1b638ae0f03a412caa45caabcda1d3d098a4e00d3607a84a3355c4ec",
                    "d32c3430aa415f26b54913523e8dfb3cbe1e3d67d9d4e5432b3307e48332f516"
                };
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261203.polish272") {
                expectedTable="45ef42f4985aa35c5c5990670d4d54f4ab8f210f7d208c2b3d520d373b31cb99";
                expectedInstalledTable="777f787b017ead5c56343848959f2ab174c040c80ef8270ee79a941a88dac6d3";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261203.polish273") {
                expectedTable="aa025623ff87ed0ce64c523d2c99b97b0bade02b449e23e1573215af1e3dd558";
                expectedInstalledTable="72d03857cea9a51210a52dfb988d1ea1a9f9fd105f57668aaabe9176662310f6";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261203.polish274") {
                expectedTable="feae63c8225c7e40e32092df93815f89d487191baeeaad5e7d61e025dcf5e0c2";
                expectedInstalledTable="bb479181209b90ac2f5cb2de1affaf14d0f5f8852d58ea7510effde8808f9b14";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261203.polish275") {
                expectedTable="dd8a0939a8feaf47186b5277a297516d35c4923b124c88db622b8ebef993452c";
                expectedInstalledTable="c0710ef61d305ec8d789771fc65948c1ca677d06b8df3b99d993e1e5de08903f";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261203.polish276") {
                expectedTable="71323bcdb518e2932371db5b8a10a282952af2efd0b72ea1cfb4db80d9739341";
                expectedInstalledTable="27ba0ca668ba97df579df7f7ffd5868e04699e004d2ef345db5fb11707e518c1";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261203.polish277") {
                expectedTable="02c8183857f333912e36f830e0704610011649e63b1adcd7486abe03ec3c4917";
                expectedInstalledTable="6de373b70bf59f231318f1a38bd2b9c279ed58780d1f49bdf172c051ea16beef";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261203.polish279") {
                expectedTable="e65abd24d7769822738be693bd82a33109d7a003b0550815db56c56c458fa1e5";
                expectedInstalledTable="5cb36b4c1a68e5cc5792ff8879630ebf3aee98dcfd35c023139d7f9f272b746f";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish280") {
                expectedTable="fde99d6a7ca864fe07db5fd717071228f955c06026145b7a7c036b685d8cd14c";
                expectedInstalledTable="57f8252d801427ddeb7271c772807e790349178685f92bac4cf5cde2ed59b0ce";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish281") {
                expectedTable="1d79d0f65a469d22f33be70a2f6d34657883f68aa83d9dd0325811bcae95e0f3";
                expectedInstalledTable="6aa37c91d4347b69a53cf98f986f33fb6ab2c0f4f41835b6eeb4b0ea5f61036b";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish282") {
                expectedTable="4fe07ff44fcf332b15096e21a6edf8680bb23b4f761e7cacac4b825520ae3065";
                expectedInstalledTable="559aae9cbd07a7e38c180d9fbba751fa398cbbf6b03c9d0ff61e707779ec3922";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish283") {
                expectedTable="aabffe4b36de3d64fc129432797f5437ea9cc6d4c558f3a5b95d778691c4c9d6";
                expectedInstalledTable="2c36c8a38e4dcb3c052ec6b83d06a446487abc83b3e79088378576eeeb4a44ab";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish284") {
                expectedTable="e7742dcd18319f3f00122d968bf4fb46938c7a36b3137865ee0f0c6539b7bcf7";
                expectedInstalledTable="a6e3bcd335cc98c9418050a1dcb379209df845a194d4dad42b0103096d50a2b0";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish285") {
                expectedTable="5f86a0062b4b309d3043a25043acd5a27cd5be065cd01faa5219da4f53f058ff";
                expectedInstalledTable="345ee1923d976f0f06a074e427dec7b874792ef2a6f31255000d8966604b82bf";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish286") {
                expectedTable="8cbc1e5af92a14731f6348894e743f9e519f1a636aac197047b5b2d622897b2b";
                expectedInstalledTable="933e023f2644566127d321c06384261cf03f244aa4ba947ca805d8bb516ae3bd";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish287") {
                expectedTable="8d658abe180f240f1457a592731aac3fd7879e510f8cd9b2c2d7f2b3e8bc98df";
                expectedInstalledTable="11e182dd96dc52c79bdcbda59aa214d59db2282f910ccc6d0f51c325b4b1fa0b";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish288") {
                expectedTable="6c499b449052ea52862cbf0a15a4ba1ae61fdb8c8caf8e4450b5c0d14801157e";
                expectedInstalledTable="facb5a8dc5585ec92b120b541c571995744a69a05398285fce27f5254b54e339";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish289") {
                expectedTable="408baf942715a1b93d9ae172a2cbcf63d289b2003fc362305ea011234a171cf4";
                expectedInstalledTable="fdadc6f1f8aa4068777fe08b3c6a3c0eceec7de226f94dfb32cf78692e5fb246";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish290") {
                expectedTable="84f5b5693361521e5f2184f6a1ba838568c98739af3745663f757fb3ada6d555";
                expectedInstalledTable="175aee0e212e19eb7b73668bd6a4f28015aaea7bb3e10d116807d97dc94f8eeb";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish291") {
                expectedTable="5ecb02ab4cc4ceaf4a1f1a35d8c58176d3d82ba8e36c82969542024b83c2be2a";
                expectedInstalledTable="d7fd8bd8a495992e78f107fb520ff92c39ba161e014726ce954d73a2c82698d4";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish292") {
                expectedTable="7691e362002af36282678a1f26a97092fec8946a17842bb4f077b218bcf314e4";
                expectedInstalledTable="21c7ddfba466cd0dac860dccaa59c75dc0b041f865ecc9658e7bbf456d76d4ee";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish293") {
                expectedTable="ea19d1d714b0920fbd060db8e2516e7ae097bbeb24a832c3b4eebed0ebf16b8b";
                expectedInstalledTable="54a68fe532ecf7b3343a7fafde8aa34ea30357a9f7e40e3ee4519bdb49527c41";
                hasTrayExit = true;
            }
            else if(owner.Version=="0.1.0-test-beta.20261204.polish294") {
                expectedTable="ad236e7754d06202fdcf026457e5a79f5c620d3b5f256fe834cfc593abaa0e93";
                expectedInstalledTable="14dfe06c7b732fd0ae949c92242cded703fed2c315d9606aef2a224ab0610963";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish296") {
                // The published Polish296 NSIS payload and its embedded uninstaller.
                expectedTable = "d719f472ffef2c7af41ff864fb0a8ffc6a3863b528d2d82897bc3e4035d7b7d1";
                expectedInstalledTable = "6b563d80733da19811519e8fa86757459d46985aab404fbf11694ac3a7b63bb9";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish299") {
                expectedTable = "be84709011d5d5128ebb76a2c41e6b6f6cae867c41b428c509287400344acb1e";
                expectedInstalledTable = "598f968844bd6e214a7f6b99298ca83067641282c6eafe8d186491828fcefa74";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish302") {
                // The original and corrected Polish302 installers contain the same application files.
                expectedTable = "bd25e097cd0a8daa8ee9c74238481b4240108e6e359bb2c511c8c7dc1ec8729d";
                expectedInstalledTable = "0c91eedaaf9adf2cccad560bf5be3f25358e576effacf41296965a4cfc56b956";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish303") {
                expectedTable = "2eb9d348808c83a65aa762386bfdb4f896a1069a534a0ab394e058a974279728";
                expectedInstalledTable = "3cc2c873111c1ce8768807becc16daa8fcb2682573fe3880f0f9c349f21894e4";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish304") {
                expectedTable = "af506c9ba04d14eac0d8b3a6eee055e4b58680bc28dc812ae9a56b82c8fecb78";
                expectedInstalledTable = "679da484bd23af11e550c641bce8cca567dd63f8feb401ccde1b7dbefb266101";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish305") {
                expectedTable = "3a33e5b4cebd3f847c4a71192b6675d60bc1a3b4fa153734d0811b5cc912f78c";
                expectedInstalledTable = "71f7809030326127ea605b0e7a801a1289f1d2d3e66eb615d096f39ceb0a5f86";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish306") {
                expectedTable = "a71ec7b4ff7f5d12794747a1828e849593610b8db058f1a989b0f63560eaa7c4";
                expectedInstalledTable = "c12b0ac8737a5905e6616ea1890f11e7dab9a6cb4465bfba5800d765c3d58dc8";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish307") {
                expectedTable = "b9e81f170ea36e40681333a446ec07eb8f7aa5f7a4ee6aab617f3d311ebc3f61";
                expectedInstalledTable = "8484b9e1a1ae4c0e11f46aec82469e59aaf19f1172dee6de5e3c71e19f5c48d1";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish308") {
                expectedTable = "f6ae220f898465f6d3670cac38aaa68b17f261a158ed32548f776822c3dcb65e";
                expectedInstalledTable = "f895ecf0629fee6aaacf589884f778bca8f82131d2029ef27696417c4562ab5b";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish309") {
                expectedTable = "21f4d661a8ebac24119d8b28fd86d6e776d14f2ec56d9ec4244ac836458f5492";
                expectedInstalledTable = "e259e9f84cde8a46fb0a10490521fee5d2d5f4b2f89622fc09ebdd54ce08da68";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish310") {
                expectedTable = "40dbfe2ab63d66df478f6c33994dd9cec7c6c36e37fe2912616eb5a827b8df92";
                expectedInstalledTable = "f01b40c4e934bcad384b92620cb9e5a3be9b772792d406215444085d3c78af55";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish311") {
                expectedTable = "4be54ef574b4d15654e2c20e9685c39e66371720995d9b3ca7b2ddb4720aa85e";
                expectedInstalledTable = "81c739281ab012f31bf48d24c6a07028c92d03acaea995a1bd7ff6487989876d";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261205.polish312") {
                expectedTable = "78c3e1f58a0ed3b1bc19b6ce13a566c58c15bb4e62438709d6fb9d00ef9b29ad";
                expectedInstalledTable = "20f3deb78e2180af40333923de53780f6fe7d693b329ea8c35d3b1fb2c3e998c";
                hasTrayExit = true;
            }
            else if (owner.Version == "0.1.0-test-beta.20261206.polish313") {
                expectedTable = "4945f4990d9061230108c199f326cfe3a9979bbe700f6b7774f00c4f883d6cd8";
                expectedInstalledTable = "b4b9778c228a64aa7aa2a927acfe0359e610e52a3031799bdfb1d2a8e994826e";
                hasTrayExit = true;
            }
            else throw new InvalidDataException("此包不支持这个旧版本："+owner.Version);
            foreach (var item in owner.Files)
                if (!File.Exists(Path.Combine(root, item.Path))) throw new IOException("原安装缺少文件：" + item.Path);
            string actualTable = FileTableSha256(owner.Files);
            if(actualTable!=expectedTable && actualTable!=expectedInstalledTable &&
                (additionalTables==null || !additionalTables.Contains(actualTable)))
                throw new InvalidDataException("安装器无法识别原安装的文件清单（"+owner.Version+"）。");
            owner.HasVerifiedTrayExit = hasTrayExit;
            return owner;
        }

        private static string FileTableSha256(IEnumerable<OwnedFile> files)
        {
            var table = new StringBuilder();
            foreach (var item in files.OrderBy(f => f.Path.Replace('\\', '/').ToLowerInvariant(), StringComparer.Ordinal))
                table.Append(item.Path.Replace('\\', '/').ToLowerInvariant()).Append('\t')
                    .Append(item.Sha256.ToLowerInvariant()).Append('\n');
            return SetupCore.Sha256(Encoding.UTF8.GetBytes(table.ToString()));
        }
        private static WizardCallbacks BuildWizardCallbacks(out string initial, out List<WizardTarget> targets,
                                                            string unpackedPayload=null) {
            string local=LocalApplicationData();var channel=InstallChannel.ForProduct(BuildIdentity.ProductId);
            string registeredRoot = RegisteredRoot(channel.ProductId);
            var warnings=new List<string>();var found=InstallDiscovery.Discover(local,key=>registeredRoot,warnings,channel);
            var sameChannel=new List<InstalledChoice>();
            SetupReleaseVersion.DowngradeException firstDowngrade = null;
            foreach(var c in found.Where(c=>c.Channel.ProductId==channel.ProductId)) {
                try {RequireQualifiedOld(c.Root,channel.ProductId,c.Profile);sameChannel.Add(c);}
                catch (SetupReleaseVersion.DowngradeException error) {
                    if (registeredRoot != null && SamePath(c.Root.TrimEnd('\\'), registeredRoot.TrimEnd('\\'))) throw;
                    if (firstDowngrade == null) firstDowngrade = error;
                }
                catch(IOException ex){warnings.Add(c.Root+" "+ex.Message);}
                catch(InvalidDataException ex){warnings.Add(c.Root+" "+ex.Message);}
            }
            var registered = sameChannel.FirstOrDefault(c => registeredRoot != null && SamePath(
                c.Root.TrimEnd(Path.DirectorySeparatorChar), registeredRoot.TrimEnd(Path.DirectorySeparatorChar)));
            if (registeredRoot != null && registered == null)
                throw new InvalidDataException("无法验证已登记的 FilesMate 安装目录：" + registeredRoot
                    + Environment.NewLine + String.Join(Environment.NewLine, warnings.ToArray()));
            if (sameChannel.Count == 0 && firstDowngrade != null) throw firstDowngrade;
            if (sameChannel.Count == 0 && found.Count != 0)
                throw new InvalidDataException("找到同渠道安装，但无法验证为可升级版本。" + Environment.NewLine + String.Join(Environment.NewLine, warnings.ToArray()));
            var manifest = SetupCore.VerifyManifest(ReadResource("FilesMate.Setup.PackageManifest.json"),
                BuildIdentity.ManifestSha256, channel.ProductId);
            var packagePaths = manifest.Files.Select(file => file.Path).Concat(new[] { UninstallRelativePath }).ToArray();
            string recommended = channel.DefaultProgramPath(local);
            initial = registered != null ? registered.Root : sameChannel.Count == 0
                ? (SetupCore.TargetPathLengthFits(recommended, packagePaths) &&
                    InstallDiscovery.AssessTarget(recommended, channel, local).Disposition == InstallDisposition.FreshInstall
                    ? recommended : "")
                : sameChannel.Count == 1 ? sameChannel[0].Root : "";
            targets=sameChannel.Select(c=>new WizardTarget{Path=c.Root,Label=c.Version+" — "+c.Root}).ToList();
            var callbacks=new WizardCallbacks();
            Func<string,WizardReview> inspect=raw=>{
                if(String.IsNullOrWhiteSpace(raw)||!Path.IsPathRooted(raw))throw new InvalidDataException("请输入完整的绝对安装路径。");
                string target=Path.GetFullPath(raw.Trim());
#if SETUP_INTERACTIVE_QA || (NSIS_WORKER && SETUP_ISOLATED_QA)
                string fixture = Path.GetDirectoryName(local) + Path.DirectorySeparatorChar;
                if (!target.StartsWith(fixture, StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException("QA installation target escaped its fixture");
#endif
                if(String.Equals(target,Path.GetPathRoot(target),StringComparison.OrdinalIgnoreCase))throw new InvalidDataException("不能安装到磁盘根目录。");
                var existing=InstallDiscovery.InspectTarget(target,channel,local);
                if (existing == null) {
                    if (sameChannel.Count != 0) throw new IOException("请选择已识别的同渠道原安装目录更新。");
                    SetupCore.RequireTargetPathLength(target, packagePaths);
                    return new WizardReview { Path = target };
                }
                SetupReleaseVersion.RequireNotOlder(existing.Version, BuildIdentity.Version);
                if (!sameChannel.Any(c => SamePath(c.Root, target))) throw new InvalidDataException("请选择已识别的同渠道原安装目录更新。");
                RequireQualifiedOld(target,channel.ProductId,existing.Profile);
                return new WizardReview { Path = target, ExistingVersion = existing.Version, Profile = existing.Profile };
            };
            callbacks.Inspect=inspect;
            Action<WizardReview, CancellationToken, bool> prepare = (reviewed, cancel, requestExit) => {
                cancel.ThrowIfCancellationRequested();
                var current=inspect(reviewed.Path);
                if(!String.Equals(current.ExistingVersion,reviewed.ExistingVersion,StringComparison.Ordinal)||!String.Equals(current.Profile,reviewed.Profile,StringComparison.OrdinalIgnoreCase))
                    throw new IOException("目标安装已发生变化，请返回并重新确认。");
                string target=current.Path;
                if(current.Update && requestExit){
                    var owner=RequireQualifiedOld(target,channel.ProductId,current.Profile);
                    if(!String.Equals(owner.Version,current.ExistingVersion,StringComparison.Ordinal))
                        throw new IOException("目标安装版本已变化，请重新确认。");
                    new WindowsGracefulProcessAccess(target,owner).Run(cancel);
                }
                cancel.ThrowIfCancellationRequested();
                RequireClosedForTarget(target);
            };
            callbacks.Prepare = (reviewed, cancel) => Task.Run(() => prepare(reviewed, cancel, true), cancel);
            callbacks.Install=(raw,cancel,beginCommit)=>{
                cancel.ThrowIfCancellationRequested();
                var current=inspect(raw);
                Action recheckFresh = current.Update ? (Action)null : () => { inspect(current.Path); };
                if (unpackedPayload != null)
                {
                    recheckFresh = () => {
                        prepare(current, cancel, false);
                        if (!current.Update && SamePath(current.Path, recommended))
                            Directory.CreateDirectory(Path.GetDirectoryName(recommended));
                    };
                }
                string profile=InstallPayload(current.Path,cancel,beginCommit,prepareReplacement:recheckFresh,
                    unpackedPayload:unpackedPayload);
                PublishManualUpgradeReceipt(profile,current.ExistingVersion);
                return profile;
            };
            callbacks.Launch=(raw,profile)=>LaunchInstalledVerified(Path.GetFullPath(raw.Trim()),profile);
            return callbacks;
        }

        private static void RunUnifiedWizard() {
            string initial;
            List<WizardTarget> targets;
            WizardCallbacks callbacks = BuildWizardCallbacks(out initial, out targets);
#if SETUP_ISOLATED_QA && !SETUP_INTERACTIVE_QA
            string qaDir=Path.GetDirectoryName(LocalApplicationData());
            File.WriteAllLines(Path.Combine(qaDir,"discovered.txt"),targets.Select(c=>c.Label));
            if(targets.Count>1)throw new IOException("需要在已验证的多个安装中明确选择；未选择任何目标。");
            var chosen=callbacks.Inspect(initial);callbacks.Prepare(chosen,CancellationToken.None).GetAwaiter().GetResult();
            callbacks.Install(chosen.Path,CancellationToken.None,null);
            File.WriteAllText(Path.Combine(qaDir,"outcome.txt"),"committed "+chosen.Path);
#else
            using(var host=new CrispWizardHost(initial,BuildIdentity.Version,targets,callbacks)) {
                host.Icon=System.Drawing.Icon.ExtractAssociatedIcon(Application.ExecutablePath);
                host.ShowDialog();
            }
#endif
        }
        private static void LaunchInstalledVerified(string target,string profile) {
                    InstallChannel channel = InstallChannel.ForProduct(BuildIdentity.ProductId);
                    var owner = SetupCore.InspectOwnedInstallation(target, channel.ProductId, profile);
                    if (!String.Equals(owner.Version, BuildIdentity.Version, StringComparison.Ordinal)) throw new IOException("安装版本发生变化，未启动。");
                    string exe = Path.GetFullPath(Path.Combine(target, "filesmate-rust.exe"));
                    SetupCore.EnsureNoReparsePointsInExistingPath(exe);
                    if (!InstallDiscovery.IsInstallProcessPath(target, exe)) throw new IOException("启动路径不属于本次安装。");
                    var file = owner.Files.Single(f => String.Equals(f.Path, "filesmate-rust.exe", StringComparison.OrdinalIgnoreCase));
                    string actualHash = SetupCore.Sha256File(exe);
                    if (!String.Equals(actualHash, file.Sha256, StringComparison.OrdinalIgnoreCase) || !String.Equals(actualHash, BuildIdentity.MainExeSha256, StringComparison.OrdinalIgnoreCase)) throw new IOException("安装后的程序校验失败，未启动。");
                    #if SETUP_ISOLATED_QA && !SETUP_INTERACTIVE_QA && !NSIS_WORKER
                    string qaRoot=Path.GetDirectoryName(LocalApplicationData());
                    string qaData=Path.Combine(qaRoot,"data"),qaSample=Path.Combine(qaRoot,"sample");
                    Directory.CreateDirectory(qaData);Directory.CreateDirectory(qaSample);
                    Process.Start(new ProcessStartInfo(exe){WorkingDirectory=target,UseShellExecute=false,Arguments="--settings-dir \""+profile+"\" --data-dir \""+qaData+"\" --sample-root \""+qaSample+"\" --open \""+qaSample+"\""});
#else
                    Process.Start(new ProcessStartInfo(exe){WorkingDirectory=target,UseShellExecute=false});
#endif
        }
        private static string InstallWithProgress(Func<string> install) {
            string retained=null;Exception failure=null;
            using(var form=new Form()) using(var label=new Label()) using(var bar=new ProgressBar()) {
                form.Text="正在安装 FilesMate";form.ClientSize=new System.Drawing.Size(680,200);
                form.StartPosition=FormStartPosition.CenterScreen;form.FormBorderStyle=FormBorderStyle.FixedDialog;
                form.MaximizeBox=false;form.MinimizeBox=false;form.ControlBox=false;
                label.SetBounds(24,32,632,70);label.Text="正在校验并更新程序文件…\r\n原配置与索引保留。完成前请勿关闭电脑。";
                bar.SetBounds(24,120,632,20);bar.Style=ProgressBarStyle.Marquee;
                form.Controls.AddRange(new Control[]{label,bar});
                WizardProgressPresentation.StyleProgress(form,label,bar);
                form.Shown += async delegate {
                    var completion=new TaskCompletionSource<string>();
                    var thread=new System.Threading.Thread(()=>{try{completion.SetResult(install());}catch(Exception ex){completion.SetException(ex);}});
                    thread.IsBackground=false;thread.SetApartmentState(System.Threading.ApartmentState.STA);thread.Start();
                    try{retained=await completion.Task;}catch(Exception ex){failure=ex;}finally{form.Close();}
                };
                form.ShowDialog();
            }
            if (failure is OperationCanceledException) throw failure;
            if (failure != null) throw new IOException(failure.Message, failure);
            return retained;
        }

        private static string InstallPayload(string target, CancellationToken cancel=default(CancellationToken),
            Action beginCommit=null, Action prepareReplacement=null, string localOverride=null,
            string programsOverride=null, IUninstallRegistrationStore registrationStore=null,
            string unpackedPayload=null) {
            cancel.ThrowIfCancellationRequested();
            byte[] manifestBytes = ReadResource("FilesMate.Setup.PackageManifest.json");
            byte[] uninstallScript = ReadResource("FilesMate.Setup.Uninstall.ps1");
            string stage = unpackedPayload ?? Path.Combine(Path.GetTempPath(), "FilesMate-Setup-Stage-" + Guid.NewGuid().ToString("N"));
            try
            {
                PackageManifest manifest;
                if (unpackedPayload == null)
                {
                    manifest = SetupCore.VerifyAndExtract(ReadResource("FilesMate.Setup.Payload.zip"), manifestBytes,
                        BuildIdentity.PayloadSha256, BuildIdentity.ManifestSha256, BuildIdentity.ProductId, stage,
                        (index,file)=>cancel.ThrowIfCancellationRequested());
                }
                else
                {
                    manifest = SetupCore.VerifyManifest(manifestBytes, BuildIdentity.ManifestSha256, BuildIdentity.ProductId);
                    SetupCore.EnsureStageMatchesManifest(stage, manifest);
                }
                if (!String.Equals(manifest.Version, BuildIdentity.Version, StringComparison.Ordinal))
                    throw new InvalidDataException("The payload version does not match this Setup build.");
                PackageFile mainExecutable = manifest.Files.FirstOrDefault(f =>
                    String.Equals(f.Path, "filesmate-rust.exe", StringComparison.OrdinalIgnoreCase));
                if (mainExecutable == null || !String.Equals(mainExecutable.Sha256, BuildIdentity.MainExeSha256, StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException("The ordinary application executable does not match this Setup build identity.");
                PackageFile launcher = mainExecutable; // Direct ordinary application entry; no legacy worker/launcher.
                if (manifest.Files.Any(f => String.Equals(f.Path, UninstallRelativePath, StringComparison.OrdinalIgnoreCase)))
                    throw new InvalidDataException("The package cannot replace the setup-owned uninstaller script.");
                if (IsFrozen243Version(manifest.Version))
                    throw new InvalidDataException("This Setup source is reserved for the latest interactive host and refuses frozen version 243.");

                SetupCore.ValidateRelativeFilePath(UninstallRelativePath);
                string stagedUninstaller = Path.Combine(stage, UninstallRelativePath);
                using (FileStream output = new FileStream(stagedUninstaller, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                {
                    output.Write(uninstallScript, 0, uninstallScript.Length);
                    output.Flush(true);
                }
                manifest.Files.Add(new PackageFile
                {
                    Path = UninstallRelativePath,
                    Size = uninstallScript.LongLength,
                    Sha256 = SetupCore.Sha256(uninstallScript)
                });
                manifest.Files = manifest.Files.OrderBy(f => f.Path, StringComparer.OrdinalIgnoreCase).ToList();
                string effectiveManifestSha256 = SetupCore.Sha256(SetupCore.SerializeManifest(manifest));

                string local = localOverride ?? LocalApplicationData();
                string profile = InstallChannel.ForProduct(BuildIdentity.ProductId).ProfilePath(local);
#if !SETUP_ISOLATED_QA
                string startMenuPrograms = programsOverride ?? Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.StartMenu), "Programs");
                WindowsIntegration integration = new WindowsIntegration(target, manifest.Version, BuildIdentity.ProductId,
                    BuildIdentity.ProductId, Path.Combine(target, launcher.Path.Replace('/', Path.DirectorySeparatorChar)),
                    Path.Combine(target, mainExecutable.Path.Replace('/', Path.DirectorySeparatorChar)),
                    Path.Combine(target, UninstallRelativePath), startMenuPrograms,
                    registrationStore ?? new CurrentUserUninstallRegistrationStore());
#endif
                cancel.ThrowIfCancellationRequested();
                if (prepareReplacement != null) prepareReplacement();
#if NATIVE_FILENAME_INDEX
                OwnerMarker previous = RequireClosedForTarget(target, local);
#else
                RequireClosedForTarget(target, local);
#endif
                cancel.ThrowIfCancellationRequested();
                Action commit=delegate {
                    cancel.ThrowIfCancellationRequested();
                    if(beginCommit!=null)beginCommit();
                    cancel.ThrowIfCancellationRequested();
#if SETUP_ISOLATED_QA
                    if(File.Exists(Path.Combine(Path.GetDirectoryName(LocalApplicationData()),"fail-before-commit")))
                        throw new IOException("QA precommit fault");
#else
                    integration.Apply();
#endif
                };
                string retainedProfile = SetupCore.InstallVerifiedPayload(stage, target, manifest,
                    effectiveManifestSha256, BuildIdentity.ProductId, profile,
                    (index,file)=>cancel.ThrowIfCancellationRequested(),commit,
#if SETUP_ISOLATED_QA
                    null);
#else
                    integration.Rollback);
#endif
#if NATIVE_FILENAME_INDEX
                if (previous != null && previous.Files.Any(file => file.Path.Replace('\\', '/').Equals(
                    "companions/lertaro-live/FilesMate.Lertaro.LiveHost.exe", StringComparison.OrdinalIgnoreCase)))
                {
#if SETUP_ISOLATED_QA
                    LegacySnapshotRetirement.Retire(retainedProfile, Path.GetDirectoryName(local));
#else
                    LegacySnapshotRetirement.Retire(retainedProfile, null);
#endif
                }
#endif
                // Refresh the icon for the replaced executable at its existing path.
                SHChangeNotify(ShcneUpdateItem, ShcnfPathW,
                    Path.Combine(target, mainExecutable.Path), IntPtr.Zero);
                return retainedProfile;

            }
            finally
            {
                if (unpackedPayload == null) SetupCore.CleanupOwnedStagingDirectory(stage);
            }
        }

        private static OwnerMarker RequireClosedForTarget(string target, string local=null) {
            var channel=InstallChannel.ForProduct(BuildIdentity.ProductId);
            string profile=channel.ProfilePath(local ?? LocalApplicationData());
            string marker=Path.Combine(target,".filesmate-test-beta-owner.json");
            if(File.Exists(marker)) {
                var owner=SetupCore.InspectOwnedInstallation(target,channel.ProductId,profile);
                SetupReleaseVersion.RequireNotOlder(owner.Version, BuildIdentity.Version);
                InstallDiscovery.RequireClosedProcesses(target,owner.Files.Select(f=>f.Path));
                return owner;
            }
            InstallDiscovery.RequireClosedProcesses(target);
            return null;
        }

        private static void ShowSuccess(string target, string profile) {
            using (var form = new Form()) using (var text = new Label()) using (var launch = new CheckBox()) using (var finish = new Button()) {
                form.Text = "安装 / 更新完成"; form.ClientSize = new System.Drawing.Size(670, 220);
                form.StartPosition = FormStartPosition.CenterScreen; form.FormBorderStyle = FormBorderStyle.FixedDialog; form.MaximizeBox = false;
                text.SetBounds(16, 16, 638, 125); text.Text = "安装已完成。配置与索引保留。\r\n程序：" + target + "\r\n配置：" + profile + "\r\n未修改默认应用、文件关联或开机启动。";
                launch.SetBounds(16, 150, 420, 26); launch.Text = "完成后启动 FilesMate"; launch.Checked = false;
                finish.SetBounds(530, 174, 120, 32); finish.Text = "完成"; finish.DialogResult = DialogResult.OK;
                form.Controls.AddRange(new Control[]{text,launch,finish}); form.AcceptButton = finish;
                WizardPresentation.StyleSuccess(form);
                bool chosen = form.ShowDialog() == DialogResult.OK && launch.Checked;
                if (GracefulClosePolicy.ShouldLaunch(true, chosen)) {
                    try {
                    InstallChannel channel = InstallChannel.ForProduct(BuildIdentity.ProductId);
                    var owner = SetupCore.InspectOwnedInstallation(target, channel.ProductId, profile);
                    if (!String.Equals(owner.Version, BuildIdentity.Version, StringComparison.Ordinal)) throw new IOException("安装版本发生变化，未启动。");
                    string exe = Path.GetFullPath(Path.Combine(target, "filesmate-rust.exe"));
                    SetupCore.EnsureNoReparsePointsInExistingPath(exe);
                    if (!InstallDiscovery.IsInstallProcessPath(target, exe)) throw new IOException("启动路径不属于本次安装。");
                    var file = owner.Files.Single(f => String.Equals(f.Path, "filesmate-rust.exe", StringComparison.OrdinalIgnoreCase));
                    string actualHash = SetupCore.Sha256File(exe);
                    if (!String.Equals(actualHash, file.Sha256, StringComparison.OrdinalIgnoreCase) || !String.Equals(actualHash, BuildIdentity.MainExeSha256, StringComparison.OrdinalIgnoreCase)) throw new IOException("安装后的程序校验失败，未启动。");
                    #if SETUP_ISOLATED_QA
                    string qaRoot=Path.GetDirectoryName(LocalApplicationData());
                    string qaData=Path.Combine(qaRoot,"data"),qaSample=Path.Combine(qaRoot,"sample");
                    Directory.CreateDirectory(qaData);Directory.CreateDirectory(qaSample);
                    Process.Start(new ProcessStartInfo(exe){WorkingDirectory=target,UseShellExecute=false,Arguments="--settings-dir \""+profile+"\" --data-dir \""+qaData+"\" --sample-root \""+qaSample+"\" --open \""+qaSample+"\""});
#else
                    Process.Start(new ProcessStartInfo(exe){WorkingDirectory=target,UseShellExecute=false});
#endif
                    } catch (Exception ex) {
                        MessageBox.Show("安装已成功，但未能启动软件。可稍后从已安装快捷方式打开。\r\n" + ex.Message, "安装完成，启动未完成", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                    }
                }
            }
        }

        private static string ChooseInstallDirectory()
        {
            string local = LocalApplicationData();
            InstallChannel channel = InstallChannel.ForProduct(BuildIdentity.ProductId);
            var warnings = new List<string>();
            var found = InstallDiscovery.Discover(local, key => RegisteredRoot(key), warnings);
            var sameChannel = found.Where(c => c.Channel.ProductId == channel.ProductId).ToList();
            string selected = null;
            using (Form form = new Form())
            using (Label heading = new Label())
            using (ListBox installs = new ListBox())
            using (Label status = new Label())
            using (TextBox pathBox = new TextBox())
            using (Button browse = new Button())
            using (Button install = new Button())
            using (Button cancel = new Button())
            using (Button inspect = new Button())
            using (Button closeContinue = new Button())
            {
                form.Text = channel.DisplayName + " 安装 / 更新修复 · " + BuildIdentity.Version;
                form.Icon = System.Drawing.Icon.ExtractAssociatedIcon(Application.ExecutablePath);
                form.ClientSize = new System.Drawing.Size(760, 420);
                form.FormBorderStyle = FormBorderStyle.FixedDialog;
                form.MaximizeBox = false;
                form.MinimizeBox = false;
                form.StartPosition = FormStartPosition.CenterScreen;
                heading.SetBounds(14, 12, 730, 45);
                heading.Text = "当前通道：" + channel.DisplayName + "。可选择安装位置；同通道更新保留原设置与索引。\r\n本版不自动建立新索引；有限保护预算达到后停止实时更新及新查询，不自动回收旧索引。";
                installs.SetBounds(14, 60, 730, 85);
                installs.HorizontalScrollbar = true;
                foreach (var item in found) installs.Items.Add(item);
                pathBox.SetBounds(14, 160, 615, 26);
                pathBox.Text = channel.DefaultProgramPath(local);
                status.SetBounds(14, 200, 730, 125);
                status.Text = found.Count == 0 ? "未找到带有效标记的已注册安装。可手动选择原程序目录或新空目录。" : "选择对应安装项进行更新 / 修复，或手动输入原目录。";
                if (warnings.Count != 0) status.Text += "\r\n部分路径未通过识别：" + String.Join("\r\n", warnings.ToArray());
                installs.SelectedIndexChanged += delegate {
                    var choice = installs.SelectedItem as InstalledChoice;
                    if (choice == null) return;
                    if (choice.Channel.ProductId != channel.ProductId)
                    {
                        status.Text = "所选安装属于 " + choice.Channel.DisplayName + "。请使用对应通道更新包，当前包不能覆盖它。\r\n路径：" + choice.Root;
                        return;
                    }
                    pathBox.Text = choice.Root;
                    install.Text = "更新 / 修复";
                    status.Text = "原版本：" + choice.Version + " → 本包版本：" + BuildIdentity.Version + "\r\n配置保留：" + choice.Profile + "\r\n点击更新后将请求此安装正常退出；未完全退出不会继续。";
                };
                browse.SetBounds(640, 158, 104, 30);
                browse.Text = "选择目录…";
                browse.Click += delegate {
                    using (var dialog = new FolderBrowserDialog())
                    {
                        dialog.Description = "选择本通道原程序目录，或全新空目录";
                        dialog.ShowNewFolderButton = true;
                        dialog.SelectedPath = Directory.Exists(pathBox.Text) ? pathBox.Text : local;
                        if (dialog.ShowDialog(form) == DialogResult.OK) pathBox.Text = dialog.SelectedPath;
                    }
                };
                inspect.SetBounds(14, 334, 210, 32);
                inspect.Text = "\u68c0\u67e5\u6240\u9009\u5b89\u88c5 / Check installation";
                inspect.Click += delegate {
                    var assessment = InstallDiscovery.AssessTarget(pathBox.Text.Trim(), channel, local);
                    status.Text = assessment.Message;
                    if (assessment.Existing != null)
                        status.Text += "\r\n" + assessment.Existing.Channel.DisplayName + " | " + assessment.Existing.Version + " | " + assessment.Existing.Root;
                };
                install.SetBounds(490, 334, 135, 32);
                install.Text = "安装 / 更新修复";
                install.Click += async delegate {
                    bool busy = false;
                    try {
                        if (String.IsNullOrWhiteSpace(pathBox.Text) || !Path.IsPathRooted(pathBox.Text))
                            throw new InvalidDataException("请输入完整的绝对安装路径。");
                        string target = Path.GetFullPath(pathBox.Text.Trim());
                        if (String.Equals(target, Path.GetPathRoot(target), StringComparison.OrdinalIgnoreCase))
                            throw new InvalidDataException("不能安装到磁盘根目录。");
                        var existing = InstallDiscovery.InspectTarget(target, channel, local);
                        if (sameChannel.Count != 0 && !sameChannel.Any(c => String.Equals(c.Root.TrimEnd('\\'), target.TrimEnd('\\'), StringComparison.OrdinalIgnoreCase)))
                            throw new InvalidDataException("请选择已识别的同通道原安装目录更新。");
                        if (existing != null) {
                            if (MessageBox.Show(form, "将更新此安装，并请求它正常退出：\r\n" + existing.Root +
                                "\r\n原配置与索引保持不变。未完成的工作由软件自身安全收尾；未完全退出时不会安装，也不会强制结束进程。继续？",
                                "更新 FilesMate", MessageBoxButtons.YesNo, MessageBoxIcon.Question, MessageBoxDefaultButton.Button2) != DialogResult.Yes) return;
                            var owner = RequireQualifiedOld(target, channel.ProductId, existing.Profile);
                            foreach (Control control in form.Controls) control.Enabled = false;
                            form.ControlBox = false; busy = true;
                            status.Text = "正在请求 FilesMate 正常退出并保存状态，请稍候…\r\n等待后台工作安全结束，最长 30 秒。不会强制结束进程。";
                            status.Refresh();
                            WizardPresentation.SetBusy(form,status.Text);
                            await Task.Run(() => new WindowsGracefulProcessAccess(target, owner).Run());
                        }
                        RequireClosedForTarget(target);
                        selected = target; form.DialogResult = DialogResult.OK;
                    } catch (Exception ex) {
                        status.Text = "尚未安装，原文件和配置未变。\r\n" + ex.Message;
                        MessageBox.Show(form, status.Text, "暂不能继续更新", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                    } finally {
                        if (busy) { foreach (Control control in form.Controls) control.Enabled = true; form.ControlBox = true; WizardPresentation.SetReady(form,status.Text); }
                    }
                };
                closeContinue.SetBounds(240, 374, 385, 32);
                closeContinue.Text = "关闭软件并继续（正常退出，不强制结束）";
                closeContinue.Click += delegate { install.PerformClick(); };
                cancel.SetBounds(640, 374, 104, 32);
                cancel.Text = "取消";
                cancel.DialogResult = DialogResult.Cancel;
                form.Controls.AddRange(new Control[] { heading, installs, pathBox, browse, status, install, cancel, inspect, closeContinue });
                form.AcceptButton = install;
                form.CancelButton = cancel;
                if (sameChannel.Count == 1) installs.SelectedItem = sameChannel[0];
                WizardPresentation.Attach(form,heading,installs,status,pathBox,browse,install,cancel,inspect,closeContinue,BuildIdentity.Version);
                return form.ShowDialog() == DialogResult.OK ? selected : null;
            }
        }

        private static byte[] ReadResource(string name)
        {
            Assembly assembly = Assembly.GetExecutingAssembly();
            using (Stream stream = assembly.GetManifestResourceStream(name))
            {
                if (stream == null) throw new InvalidDataException("Embedded Setup resource is missing: " + name);
                if (stream.Length > SetupCore.MaxEmbeddedPayloadBytes) throw new InvalidDataException("Embedded Setup resource is too large.");
                using (MemoryStream result = new MemoryStream())
                {
                    stream.CopyTo(result);
                    return result.ToArray();
                }
            }
        }

        private static bool IsFrozen243Version(string version)
        {
            return String.Equals(version, "243", StringComparison.OrdinalIgnoreCase) ||
                version.StartsWith("243.", StringComparison.OrdinalIgnoreCase) ||
                version.StartsWith("243-", StringComparison.OrdinalIgnoreCase) ||
                version.StartsWith("243+", StringComparison.OrdinalIgnoreCase) ||
                version.StartsWith("243_", StringComparison.OrdinalIgnoreCase);
        }
    }

#if !SETUP_BUILD_IDENTITY
    internal static class BuildIdentity
    {
        // Replaced by Build-Setup.ps1 only after a latest ordinary interactive host is verified.
        public const string ProductId = "UNBUILT";
        public const string Version = "UNBUILT";
        public const string PayloadSha256 = "UNBUILT";
        public const string ManifestSha256 = "UNBUILT";
        public const string MainExeSha256 = "UNBUILT";
    }
#endif
}
