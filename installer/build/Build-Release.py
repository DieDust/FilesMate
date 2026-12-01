"""Stage and verify Windows installer and portable packages from Cargo outputs."""

import argparse
from hashlib import file_digest
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory
from urllib.request import Request, urlopen
from zipfile import ZIP_DEFLATED, ZipFile


BUILD = Path(__file__).resolve().parent
RUNTIME = BUILD.parent / "runtime"
FEATURES = "native-search-default,experimental-compact-hot-display,c-folder-cover-v4"
TARGET = "x86_64-pc-windows-msvc"
RUST_IMAGES = ("filesmate-rust.exe", "filesmate-index-worker.exe", "fm-shell-menu-host.exe")


def digest(path):
    with path.open("rb") as stream:
        return file_digest(stream, "sha256").hexdigest()


def verify_copy(origin, destination, expected):
    if digest(origin) != expected:
        raise ValueError(f"Unexpected SHA-256 for {origin.name}")
    shutil.copyfile(origin, destination)


def stage_pdfium(spec, application, work, local_archive):
    archive = local_archive or work / "pdfium-win-x64.tgz"
    if local_archive is None:
        request = Request(spec["url"], headers={"User-Agent": "FilesMate release build"})
        with urlopen(request, timeout=50) as response:
            data = response.read(16 * 1024 * 1024 + 1)
        if len(data) > 16 * 1024 * 1024:
            raise ValueError("Unexpected size for the pinned PDFium archive")
        archive.write_bytes(data)
    if digest(archive) != spec["archive_sha256"]:
        raise ValueError("PDFium archive SHA-256 mismatch")

    output = application / "pdf-engine"
    notices = output / "notices"
    notices.mkdir(parents=True)
    with tarfile.open(archive, "r:gz") as release:
        binary = release.extractfile("bin/pdfium.dll")
        if binary is None:
            raise ValueError("PDFium dynamic library is missing")
        with binary, (output / "pdfium.dll").open("wb") as target:
            shutil.copyfileobj(binary, target)
        for member in release:
            name = Path(member.name)
            if name.is_absolute() or ".." in name.parts:
                raise ValueError("Invalid PDFium archive path")
            if member.isfile() and (name.parts[0] == "licenses" or name.name in {"LICENSE", "VERSION", "args.gn"}):
                destination = notices / name
                destination.parent.mkdir(parents=True, exist_ok=True)
                with release.extractfile(member) as stream, destination.open("wb") as target:
                    shutil.copyfileobj(stream, target)
    if digest(output / "pdfium.dll") != spec["dll_sha256"]:
        raise ValueError("PDFium DLL SHA-256 mismatch")
    (notices / "PROVENANCE.json").write_text(json.dumps(spec, indent=2) + "\n", encoding="utf-8")


def stage_licenses(args, application):
    directory = application / "licenses"
    directory.mkdir()
    files = {
        "LICENSE": "LICENSE",
        "NOTICE": "NOTICE",
        "THIRD-PARTY-NOTICES.md": "THIRD-PARTY-NOTICES.md",
        "NSIS-COPYING.txt": "installer/NSIS-COPYING.txt",
        "gpui-LICENSE-APACHE": "vendor/gpui/LICENSE-APACHE",
        "accesskit_windows-LICENSE-APACHE": "vendor/accesskit_windows/LICENSE-APACHE",
        "accesskit_windows-LICENSE-MIT": "vendor/accesskit_windows/LICENSE-MIT",
        "Unicode-Pinyin-Data.txt": "crates/directory/UNICODE-ALPHABET-LICENSE.txt",
        "Document-Content-MIT.txt": "crates/desktop/src/body_content/LICENSE.txt",
        "Kubai-Icons.txt": "crates/desktop/assets/kubai-tag-icons/LICENSE",
    }
    for destination, source in files.items():
        shutil.copyfile(args.source / source, directory / destination)

    command = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET,
               "--manifest-path", str(args.source / "Cargo.toml"), "--features", FEATURES]
    packages = json.loads(subprocess.check_output(command, cwd=args.source))["packages"]
    with (directory / "Rust-crate-notices.txt").open("w", encoding="utf-8", newline="\n") as output:
        for package in sorted(packages, key=lambda entry: (entry["name"], entry["version"])):
            if package["source"] is None:
                continue
            print(f"{package['name']} {package['version']} | {package['license'] or 'See package license'}", file=output)
            print(package["repository"] or f"https://crates.io/crates/{package['name']}", file=output)
            root = Path(package["manifest_path"]).parent
            paths = {path for path in root.iterdir()
                     if path.is_file() and path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "COPYRIGHT"))}
            if package["license_file"]:
                paths.add(root / package["license_file"])
            for path in sorted(paths):
                print(f"\n{path.name}\n{path.read_text(encoding='utf-8-sig', errors='replace')}", file=output)
            print(file=output)


def prepare_stage(args):
    application = args.stage / "application"
    application.mkdir(parents=True)
    for name in RUST_IMAGES:
        shutil.copyfile(args.cargo_output / name, application / name)
    spec = json.loads((RUNTIME / "preview-support.json").read_bytes())
    for name, expected in spec["files"].items():
        verify_copy(RUNTIME / name, application / name, expected)
    shutil.copyfile(args.vc_runtime, application / "vcruntime140.dll")
    stage_pdfium(spec["pdfium"], application, args.stage, args.pdfium_archive)
    stage_licenses(args, application)
    exe = application / "filesmate-rust.exe"
    version = subprocess.check_output([
        "powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
        "(Get-Item -LiteralPath $env:FILESMATE_STAGED_IMAGE).VersionInfo.ProductVersion",
    ], env=dict(os.environ, FILESMATE_STAGED_IMAGE=str(exe)), text=True).strip()
    if version != args.version:
        raise ValueError(f"The staged executable reports {version}, expected {args.version}")
    roles = (*RUST_IMAGES, *spec["files"], "pdf-engine/pdfium.dll", "vcruntime140.dll")
    files = [{"path": file.relative_to(application).as_posix(), "size": file.stat().st_size,
              "sha256": digest(file)} for file in sorted(application.rglob("*")) if file.is_file()]
    hashes = {file["path"]: file["sha256"] for file in files}
    manifest = args.stage / "setup/PackageManifest.json"
    manifest.parent.mkdir()
    manifest.write_text(json.dumps({"schema": 1, "product_id": "FilesMate.TestBeta.StartupP0",
        "version": args.version, "search_engine": "filesmate-native-filename-v1",
        "files": files, "runtime_roles": {name: hashes[name] for name in roles},
    }, indent=2) + "\n", encoding="utf-8")
    return exe, manifest, hashes


def build_portable(application, hashes, archive, stage, verify):
    with ZipFile(archive, "x", compression=ZIP_DEFLATED) as bundle:
        bundle.writestr(".filesmate-portable", "FilesMate portable v1\n")
        for relative in hashes:
            bundle.write(application / relative, relative)

    with TemporaryDirectory(prefix="portable-", dir=stage) as temporary:
        extracted = Path(temporary) / "FilesMate Portable"
        with ZipFile(archive) as bundle:
            bundle.extractall(extracted)
        for relative, expected in hashes.items():
            if digest(extracted / relative) != expected:
                raise ValueError(f"Portable payload differs from the manifest: {relative}")
        verify(extracted / RUST_IMAGES[0], stage, portable=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--cargo-output", type=Path, required=True)
    parser.add_argument("--vc-runtime", type=Path, required=True)
    parser.add_argument("--makensis", type=Path, required=True)
    parser.add_argument("--stage", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--version", required=True)
    parser.add_argument("--update-channel", action="store_true",
                        help="Use a GitHub installer filename discoverable by older FilesMate versions.")
    parser.add_argument("--pdfium-archive", type=Path)
    args = parser.parse_args()
    polish = re.fullmatch(r"\d+\.\d+\.\d+-test-beta\.\d{8}\.polish(\d+)", args.version)
    if not polish:
        parser.error("Use a version accepted by the FilesMate NSIS recipe")
    for name in ("source", "cargo_output", "stage", "out", "makensis", "vc_runtime"):
        setattr(args, name, getattr(args, name).resolve())
    args.stage.mkdir(parents=True, exist_ok=False)
    args.out.mkdir(parents=True, exist_ok=False)
    exe, manifest, hashes = prepare_stage(args)
    verify = runpy.run_path(str(BUILD / "Verify-Staged.py"))["verify"]
    verify(exe, args.stage)
    receipt = {"startup_smoke_passed": True, "normal_exit_passed": True,
               "profile_isolation_verified": True, "native_index_smoke_passed": True,
               "candidate_version": args.version, "main_exe_sha256": hashes[exe.name],
               "package_manifest_sha256": digest(manifest)}
    (manifest.parent / "HostReceipt.json").write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    installer_name = (f"FilesMate-Rust-Polish{polish[1]}-Upgrade-x64.exe"
                      if args.update_channel else f"FilesMate-Polish{polish[1]}-Setup-x64.exe")
    installer = args.out / installer_name
    portable = args.out / f"FilesMate-Polish{polish[1]}-Portable-x64.zip"
    build_portable(exe.parent, hashes, portable, args.stage, verify)
    subprocess.run([sys.executable, args.source / "installer/build/Build-Nsis.py", "--package", args.stage,
                    "--makensis", args.makensis, "--output", installer], check=True)
    checksums = "".join(f"{digest(asset)}  {asset.name}\n" for asset in (installer, portable))
    (args.out / "SHA256SUMS.txt").write_text(checksums, encoding="ascii", newline="\n")


if __name__ == "__main__":
    main()
