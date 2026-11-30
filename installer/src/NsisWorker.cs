#if NSIS_WORKER
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text;
using System.Threading;
using System.Windows.Forms;

namespace FilesMate.Setup
{
    internal static partial class SetupApp
    {
        private static int RunNsisWorker(string[] args)
        {
            string sandbox = Path.GetDirectoryName(Application.ExecutablePath);
            string result = Path.Combine(sandbox, "status.ini");
            string payload = Path.Combine(sandbox, "payload");
            try
            {
                SetupCore.EnsureNoReparsePointsInExistingPath(sandbox);
                EnsureSupportedPlatform();
                string local = LocalApplicationData();
                var channel = InstallChannel.ForProduct(BuildIdentity.ProductId);
                if (args.Length == 4 && args[0] == "in-app" && args[2] == "--filesmate-update")
                {
                    bool completed = RunInAppUpdate(args[3], args[1], local, null, null,
                        LaunchInstalledVerified, false, payload);
                    return completed ? 0 : 2;
                }
                if (args.Length == 2 && args[0] == "launch")
                {
#if !SETUP_ISOLATED_QA
                    LaunchInstalledVerified(Path.GetFullPath(args[1]), channel.ProfilePath(local));
#endif
                    return 0;
                }

                string initial;
                List<WizardTarget> targets;
                WizardCallbacks callbacks = BuildWizardCallbacks(out initial, out targets, payload);
                if (args.Length == 1 && args[0] == "discover")
                {
                    WriteNsisResult(result, new Dictionary<string, string> {
                        { "path", initial },
                        { "count", targets.Count.ToString(System.Globalization.CultureInfo.InvariantCulture) },
                        { "choices", String.Join("  |  ", targets.Select(t => t.Path)) }
                    });
                    return 0;
                }
                if (args.Length == 2 && args[0] == "inspect")
                {
                    var review = callbacks.Inspect(args[1]);
                    string parent = Path.GetDirectoryName(review.Path);
                    if (!Directory.Exists(parent) && !SamePath(review.Path, channel.DefaultProgramPath(local)))
                        throw new IOException("请选择已有的上级目录，再指定 FilesMate 的安装文件夹。");
                    WriteNsisResult(result, new Dictionary<string, string> {
                        { "path", review.Path },
                        { "upgrade", review.Update ? "1" : "0" }
                    });
                    return 0;
                }
                if (args.Length == 2 && args[0] == "prepare")
                {
                    var review = callbacks.Inspect(args[1]);
                    callbacks.Prepare(review, CancellationToken.None).GetAwaiter().GetResult();
                    return 0;
                }
                if (args.Length == 2 && args[0] == "install")
                {
                    callbacks.Install(args[1], CancellationToken.None, null);
                    return 0;
                }
                throw new InvalidDataException("无法识别安装参数。");
            }
            catch (Exception error)
            {
                try
                {
                    WriteNsisResult(result, new Dictionary<string, string> { { "message", error.Message } });
#if SETUP_ISOLATED_QA
                    File.WriteAllText(Path.Combine(Path.GetDirectoryName(LocalApplicationData()), "install-error.txt"), error.ToString());
#endif
                }
                catch (Exception writeError) { System.Diagnostics.Trace.TraceWarning("{0}", writeError.Message); }
                return 1;
            }
        }

        private static void WriteNsisResult(string path, Dictionary<string, string> fields)
        {
            SetupCore.EnsureNoReparsePointsInExistingPath(path);
            var lines = new List<string> { "[result]" };
            lines.AddRange(fields.Select(f => f.Key + "=" + (f.Value ?? "").Replace('\r', ' ').Replace('\n', ' ')));
            File.WriteAllLines(path, lines, Encoding.Unicode);
        }
    }
}
#endif
