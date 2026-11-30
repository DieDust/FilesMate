"""Build a per-user NSIS installer from a verified FilesMate package manifest."""

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import tempfile


SOURCE = Path(__file__).resolve().parents[1]
FRAMEWORK = Path(os.environ["WINDIR"]) / "Microsoft.NET/Framework64/v4.0.30319"
NATIVE_SEARCH_ENGINE = "filesmate-native-filename-v1"


def legacy_index_path(path):
    name = str(path).casefold()
    return name.startswith("companions/lertaro-live/") or name in {
        "filesmate.indexaccess.exe", "filesmate.indexaccess.exe.config",
    }


def sha256(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package", type=Path, required=True)
    parser.add_argument("--setup-source", type=Path, default=SOURCE)
    parser.add_argument("--makensis", type=Path, default=shutil.which("makensis"))
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--qa-root", type=Path)
    args = parser.parse_args()
    if args.makensis is None:
        parser.error("Install NSIS and add it to PATH, or specify --makensis.")
    package = args.package.resolve(strict=True)
    manifest_path = package / "setup/PackageManifest.json"
    manifest = json.loads(manifest_path.read_bytes())
    receipt = json.loads((package / "setup/HostReceipt.json").read_bytes())
    manifest_sha = sha256(manifest_path)
    version = manifest["version"]
    native_index = manifest.get("search_engine") == NATIVE_SEARCH_ENGINE
    if (manifest_sha != receipt["package_manifest_sha256"]
            or version != receipt["candidate_version"]
            or not receipt["startup_smoke_passed"]
            or not receipt["normal_exit_passed"]
            or not receipt["profile_isolation_verified"]):
        raise ValueError("Manifest and verified desktop receipt disagree")
    if native_index and receipt.get("native_index_smoke_passed") is not True:
        raise ValueError("The native search installer requires a verified filesystem search smoke test")

    version_match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)-test-beta\.\d+\.polish(\d+)", version)
    if version_match is None:
        raise ValueError(f"Unsupported package version: {version}")
    output = args.output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    setup_source = args.setup_source.resolve(strict=True)
    sources = setup_source / "src"
    with tempfile.TemporaryDirectory(prefix="stage-") as work_name:
        work = Path(work_name)
        payload = work / "payload"
        payload.mkdir()
        seen = set()
        for item in manifest["files"]:
            path = PurePosixPath(item["path"])
            if (path.is_absolute() or ".." in path.parts or "\\" in str(path)
                    or ":" in str(path) or str(path).casefold() in seen):
                raise ValueError(f"Invalid manifest entry: {path}")
            if native_index and legacy_index_path(path):
                raise ValueError(f"The native search payload contains a retired engine component: {path}")
            seen.add(str(path).casefold())
            origin = package / "application" / path
            staged = payload / path
            staged.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(origin, staged)
            if staged.stat().st_size != item["size"] or sha256(staged) != item["sha256"]:
                raise ValueError(f"Package file does not match manifest: {path}")
        main_sha = sha256(payload / "filesmate-rust.exe")
        if main_sha != receipt["main_exe_sha256"]:
            raise ValueError("The desktop executable differs from the verified build")
        identity = {
            "ProductId": manifest["product_id"],
            "Version": version,
            "ManifestSha256": manifest_sha,
            "MainExeSha256": main_sha,
            "PayloadSha256": "",
        }
        defines = ["SETUP_BUILD_IDENTITY", "NSIS_WORKER"]
        if native_index:
            defines.append("NATIVE_FILENAME_INDEX")
        if args.qa_root is not None:
            qa_root = args.qa_root.resolve(strict=True)
            if package / "qa" not in qa_root.parents or package / "qa" not in output.parents:
                raise ValueError("QA fixture and installer must stay within the package's QA directory")
            identity["QaRoot"] = str(qa_root)
            defines.append("SETUP_ISOLATED_QA")
        generated = work / "BuildIdentity.g.cs"
        constants = [f"    public const string {key} = {json.dumps(value)};"
                     for key, value in identity.items()]
        generated.write_text("namespace FilesMate.Setup { internal static class BuildIdentity {\n"
                             + "\n".join(constants) + "\n} }\n", encoding="utf-8")
        worker = work / "FilesMate.Setup.Worker.exe"
        references = ["System.IO.Compression", "System.IO.Compression.FileSystem",
                      "System.Runtime.Serialization", "System.Windows.Forms", "System.Drawing"]
        if native_index:
            references.append("System.Numerics")
        subprocess.run([
            str(FRAMEWORK / "csc.exe"), "/nologo", "/target:winexe", "/optimize+",
            "/codepage:65001", "/define:" + ";".join(defines), f"/out:{worker}",
            f"/win32manifest:{sources / 'app.manifest'}", f"/win32icon:{sources / 'filesmate.ico'}",
            f"/resource:{manifest_path},FilesMate.Setup.PackageManifest.json",
            f"/resource:{sources / 'Uninstall-FilesMate-Test-Beta.ps1'},FilesMate.Setup.Uninstall.ps1",
            *(f"/reference:{FRAMEWORK / (dll + '.dll')}" for dll in references),
            *(str(cs) for cs in sorted(sources.glob("*.cs")) if cs.name != "BuildPayloadProbe.cs"),
            str(generated),
        ], check=True)

        # Read all four bundled languages as UTF-8 on every build machine.
        subprocess.run([
            str(args.makensis.resolve(strict=True)), "/V2", "/INPUTCHARSET", "UTF8",
            f"/DOUTPUT={output}", f"/DWORKER={worker}", f"/DPAYLOAD={payload}",
            f"/DAPP_ICON={sources / 'filesmate.ico'}", f"/DRELEASE_NAME={version}",
            f"/DFILE_VERSION={'.'.join(version_match.groups())}",
            *(["/DNATIVE_FILENAME_INDEX"] if native_index else []), str(setup_source / "FilesMate.nsi"),
        ], check=True)
    print(json.dumps({"path": str(output), "version": version, "bytes": output.stat().st_size,
                      "sha256": sha256(output), "payload_files": len(seen),
                      "desktop_sha256": main_sha, "isolated_qa": args.qa_root is not None}))


if __name__ == "__main__":
    main()
