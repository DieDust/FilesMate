using System.Buffers.Binary;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.IO.Pipes;
using System.Runtime.InteropServices;
using System.Security.Principal;
using System.Text;
using FilesMate.Lertaro.ProductContract;
using Microsoft.Win32.SafeHandles;

internal static class BatchApproval
{
    private const byte Accepted = 0xAC;
    private const int MaximumCommandBytes = 192;

    internal static async Task<int> RunAsync(string[] args)
    {
        try
        {
            if (args.Length != 5 ||
                !uint.TryParse(args[1], NumberStyles.None, CultureInfo.InvariantCulture, out var pid) ||
                !ulong.TryParse(args[2], NumberStyles.None, CultureInfo.InvariantCulture, out var creation) ||
                !ValidToken(args[3]) ||
                args[4].Length is < 2 or > 26 ||
                args[4].Any(c => c is < 'A' or > 'Z') ||
                args[4].Distinct().Count() != args[4].Length)
                return 3;

            string helper = Environment.ProcessPath ?? throw new InvalidOperationException();
            string directory = Path.GetDirectoryName(helper)!;
            string expectedApp = Path.GetFullPath(Path.Combine(directory, "..", "..", "filesmate-rust.exe"));
            using var parent = OpenProcess(0x00101000, false, pid);
            if (parent.IsInvalid || pid == 0 || creation == 0 || !GetProcessTimes(parent, out var actual, out _, out _, out _) ||
                actual != creation || !StringComparer.OrdinalIgnoreCase.Equals(ImagePath(parent), expectedApp))
                return 3;

            using var user = WindowsIdentity.GetCurrent();
            string sid = user.User?.Value ?? throw new UnauthorizedAccessException();
            using var caller = new OrdinaryPipeVisibility(pid, sid);
            using var lifetime = new CancellationTokenSource();
            var parentEnded = caller.WaitForParentExitAsync(lifetime.Token);
            var session = ServeAsync("FilesMate-Lertaro-" + args[3], args[4], caller, helper, directory, args[1], sid, lifetime.Token);
            try
            {
                if (await Task.WhenAny(parentEnded, session) == parentEnded)
                    lifetime.Cancel();
                await session;
                return 0;
            }
            finally
            {
                lifetime.Cancel();
                try { await parentEnded; }
                catch (OperationCanceledException) { }
            }
        }
        catch (OperationCanceledException) { return 2; }
        catch { return 3; }
    }

    private static async Task ServeAsync(string endpoint, string letters, OrdinaryPipeVisibility caller,
                                          string helper, string directory, string pid, string sid, CancellationToken lifetime)
    {
        using var pipe = SameUserPipeEndpoint.Create(endpoint, sid);
        using (var first = CancellationTokenSource.CreateLinkedTokenSource(lifetime))
        {
            first.CancelAfter(TimeSpan.FromSeconds(20));
            await pipe.WaitForConnectionAsync(first.Token);
        }
        var remaining = letters.ToHashSet();
        var header = new byte[2];
        while (remaining.Count != 0 && await pipe.ReadAsync(header.AsMemory(0, 1), lifetime) != 0)
        {
            using var frame = CancellationTokenSource.CreateLinkedTokenSource(lifetime);
            frame.CancelAfter(TimeSpan.FromSeconds(12));
            CancellationToken token = frame.Token;
            await pipe.ReadExactlyAsync(header.AsMemory(1, 1), token);
            caller.AuthenticateRequest(pipe);
            char letter = (char)header[0];
            int size = header[1];
            if (!remaining.Remove(letter) || size is <= 0 or > MaximumCommandBytes)
                throw new InvalidDataException();
            var message = new byte[size];
            await pipe.ReadExactlyAsync(message, token);
            caller.AuthenticateRequest(pipe);
            string[] fields = Encoding.ASCII.GetString(message).Split(' ');
            if (!ValidBootstrap(fields, pid))
                throw new InvalidDataException();
            await StartBootstrapAsync(pipe, caller, helper, directory, fields, token);
        }
    }

    private static async Task StartBootstrapAsync(NamedPipeServerStream pipe, OrdinaryPipeVisibility caller,
                                                   string helper, string directory, string[] fields, CancellationToken token)
    {
        var info = new ProcessStartInfo(helper) { UseShellExecute = false, WorkingDirectory = directory, CreateNoWindow = true };
        foreach (string field in fields)
            info.ArgumentList.Add(field);

        // The same bundled bootstrap that handles an individually approved drive.
        // Until its receipt is acknowledged, no source plan is sent by the desktop.
        using var child = Process.Start(info) ?? throw new InvalidOperationException();
        bool received = false;
        try
        {
            if (!GetProcessTimes(child.SafeHandle, out var created, out _, out _, out _))
                throw new InvalidOperationException();
            var reply = new byte[12];
            BinaryPrimitives.WriteUInt32LittleEndian(reply, checked((uint)child.Id));
            BinaryPrimitives.WriteUInt64LittleEndian(reply.AsSpan(4), created);
            await pipe.WriteAsync(reply, token);
            var ack = new byte[1];
            await pipe.ReadExactlyAsync(ack, token);
            caller.AuthenticateRequest(pipe);
            received = ack[0] == Accepted;
            if (!received)
                throw new InvalidDataException();
            await pipe.WriteAsync(new byte[] { Accepted }, token);
        }
        finally
        {
            if (!received && !child.HasExited)
            {
                try { child.Kill(); }
                catch (InvalidOperationException) { }
                using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(3));
                await child.WaitForExitAsync(deadline.Token);
            }
        }
    }

    private static bool ValidToken(string value) => Guid.TryParseExact(value, "N", out var id) && id != Guid.Empty;

    private static bool ValidBootstrap(string[] fields, string pid) =>
        fields.Length == 7 && fields[0] == "--live-bootstrap" && fields[1] == pid &&
        fields[2..6].All(ValidToken) && fields[2..6].Distinct(StringComparer.OrdinalIgnoreCase).Count() == 4 &&
        ulong.TryParse(fields[6], NumberStyles.None, CultureInfo.InvariantCulture, out var incarnation) && incarnation > 0;

    private static string ImagePath(SafeProcessHandle process)
    {
        var image = new StringBuilder(32768);
        uint size = (uint)image.Capacity;
        if (!QueryFullProcessImageNameW(process, 0, image, ref size))
            throw new InvalidOperationException();
        string path = image.ToString();
        return Path.GetFullPath(path.StartsWith(@"\\?\", StringComparison.Ordinal) ? path[4..] : path);
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern SafeProcessHandle OpenProcess(uint access, [MarshalAs(UnmanagedType.Bool)] bool inherit, uint pid);

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetProcessTimes(SafeProcessHandle process, out ulong creation, out ulong exit, out ulong kernel, out ulong user);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool QueryFullProcessImageNameW(SafeProcessHandle process, uint flags, StringBuilder path, ref uint size);
}
