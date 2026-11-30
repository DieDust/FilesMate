using System;
using System.IO;
using System.Linq;
using FilesMate.Setup;

internal static class BuildPayloadProbe
{
    private static int Main(string[] args)
    {
        if (args.Length != 4)
        {
            Console.Error.WriteLine("Usage: BuildPayloadProbe <payload.zip> <manifest.json> <product-id> <owned-stage-dir>");
            return 2;
        }
        string stage = Path.GetFullPath(args[3]);
        try
        {
            if (new FileInfo(args[0]).Length > SetupCore.MaxEmbeddedPayloadBytes)
                throw new InvalidDataException("Payload archive exceeds the Setup size limit.");
            byte[] archive = File.ReadAllBytes(args[0]);
            byte[] manifestBytes = File.ReadAllBytes(args[1]);
            PackageManifest manifest = SetupCore.VerifyAndExtract(archive, manifestBytes,
                SetupCore.Sha256(archive), SetupCore.Sha256(manifestBytes), args[2], stage, null);
            string[] roles = { "filesmate-rust.exe", "fm-shell-menu-host.exe", "companions/lertaro-live/FilesMate.Lertaro.Host.exe", "companions/lertaro-live/FilesMate.Lertaro.LiveHost.exe", "companions/lertaro-live/FilesMate.Lertaro.SourceCapture.exe", "companions/lertaro-live/Lertaro.Core.dll", "filesmate-index-worker.exe", "filesmate-mf-waveform-worker.exe", "filesmate-office-preview-x64.exe", "filesmate-office-preview-x86.exe", "pdf-engine/pdfium.dll", "vcruntime140.dll" };
            if(manifest.Files.Count != 448) throw new InvalidDataException("Expected the frozen complete 448-file runtime.");
            PackageFile main = manifest.Files.SingleOrDefault(f => f.Path == roles[0]);
            for(int i=0;i<roles.Length;i++) {
                PackageFile role=manifest.Files.SingleOrDefault(f=>f.Path==roles[i]);
                if(role==null) throw new InvalidDataException("Missing runtime role: "+roles[i]);
                string measured=SetupCore.Sha256File(Path.Combine(stage,role.Path.Replace('/',Path.DirectorySeparatorChar)));
                if(!String.Equals(role.Sha256,measured,StringComparison.OrdinalIgnoreCase)) throw new InvalidDataException("Runtime role hash mismatch");
                Console.WriteLine("RuntimeRole"+i+"="+measured);
            }
            if (manifest.Files.Any(f => String.Equals(f.Path, "Uninstall-FilesMate-Test-Beta.ps1", StringComparison.OrdinalIgnoreCase)))
                throw new InvalidDataException("The payload must not replace the setup-owned uninstaller script.");
            Console.WriteLine("Version=" + manifest.Version);
            Console.WriteLine("PayloadSha256=" + SetupCore.Sha256(archive));
            Console.WriteLine("ManifestSha256=" + SetupCore.Sha256(manifestBytes));
            Console.WriteLine("MainExeSha256=" + main.Sha256.ToLowerInvariant());
            Console.WriteLine("MainExeMeasuredSha256=" + SetupCore.Sha256File(Path.Combine(stage, main.Path.Replace('/', Path.DirectorySeparatorChar))));
            return 0;
        }
        catch (Exception ex)
        {
            Console.Error.WriteLine(ex.ToString());
            return 1;
        }
    }
}
