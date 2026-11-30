using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Security.Principal;
using FilesMate.Lertaro.ProductContract;
using Microsoft.Win32.SafeHandles;

internal static class ScheduledResume
{
    internal static async Task<int> RunAsync(string[] args)
    {
        try
        {
            if (args.Length != 8 || !uint.TryParse(args[1], NumberStyles.None, CultureInfo.InvariantCulture, out uint pid) ||
                !ulong.TryParse(args[2], NumberStyles.None, CultureInfo.InvariantCulture, out ulong creation) ||
                !Guid.TryParseExact(args[6], "N", out Guid receipt) || pid == 0 || creation == 0 || receipt == Guid.Empty)
                return 3;
            using var identity = WindowsIdentity.GetCurrent();
            if (!new WindowsPrincipal(identity).IsInRole(WindowsBuiltInRole.Administrator)) return 3;
            string sid = identity.User?.Value ?? throw new UnauthorizedAccessException();
            using var parent = OpenProcess(0x101000, false, pid);
            if (parent.IsInvalid || !GetProcessTimes(parent, out ulong actual, out _, out _, out _) || actual != creation)
                return 3;

            // This pipe is separate from the real bootstrap and bound to the original caller.
            using (var caller = new OrdinaryPipeVisibility(pid, sid))
            using (var pipe = SameUserPipeEndpoint.Create("FilesMate-Lertaro-" + receipt.ToString("N"), sid))
            using (var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(12)))
            {
                await pipe.WaitForConnectionAsync(deadline.Token);
                byte[] ready = new byte[1];
                await pipe.ReadExactlyAsync(ready, deadline.Token);
                caller.AuthenticateRequest(pipe);
                if (ready[0] != 0xAC) return 3;
                await pipe.WriteAsync(ready, deadline.Token);
                await pipe.FlushAsync(deadline.Token);
            }

            string[] bootstrap = ["--live-bootstrap", args[1], .. args[3..]];
            return await Lertaro.Core.ReadOnlyProductBootstrap.RunAuthorizedResumeAsync(bootstrap);
        }
        catch (OperationCanceledException) { return 2; }
        catch { return 3; }
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern SafeProcessHandle OpenProcess(uint access, [MarshalAs(UnmanagedType.Bool)] bool inherit, uint pid);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetProcessTimes(SafeProcessHandle process, out ulong creation, out ulong exit,
        out ulong kernel, out ulong user);
}
