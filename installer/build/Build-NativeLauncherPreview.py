"""Build a per-user setup from the verified native launcher preview ZIP."""

import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import tempfile
import zipfile


INSTALLER = Path(__file__).resolve().parent.parent
SETTINGS_SEED = PurePosixPath("PreviewSettings/settings.json")
REQUIRED = {
    SETTINGS_SEED,
    PurePosixPath("filesmate-rust.exe"),
    PurePosixPath("filesmate-native-index.exe"),
    PurePosixPath("SampleFiles/Trailmark 现场路线.txt"),
}


def sha256(path):
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def stage_archive(archive, stage):
    files = {}
    with zipfile.ZipFile(archive) as zipped:
        for entry in zipped.infolist():
            if entry.is_dir():
                continue
            relative = PurePosixPath(entry.filename)
            if relative.is_absolute() or not relative.parts or any(
                part in (".", "..") or part.endswith((".", " "))
                or any(char in '<>:"\\|?*' or ord(char) < 32 for char in part)
                for part in relative.parts
            ):
                raise ValueError(f"Invalid payload path: {entry.filename!r}")
            if relative.parts[0].casefold() in {"previewdata", "sampleindex"}:
                raise ValueError(f"Unexpected profile data: {entry.filename}")
            key = str(relative).casefold()
            if key in files:
                raise ValueError(f"Duplicate payload path: {entry.filename}")
            destination = stage.joinpath(*relative.parts)
            destination.parent.mkdir(parents=True, exist_ok=True)
            with zipped.open(entry) as source, destination.open("xb") as target:
                shutil.copyfileobj(source, target)
            files[key] = relative
    result = set(files.values())
    if missing := REQUIRED - result:
        raise ValueError(f"Missing native preview files: {', '.join(map(str, sorted(missing)))}")
    return result


def literal(path):
    return str(path).replace("$", "$$")


def write_payload_lists(stage, files, work):
    install, uninstall, directories = [], [], set()
    for relative in sorted(files - {SETTINGS_SEED}):
        path = Path(*relative.parts)
        target = "$INSTDIR" if path.parent == Path(".") else f'$INSTDIR\\{literal(path.parent)}'
        install.extend([f'SetOutPath "{target}"', f'File "{literal(stage / path)}"'])
        uninstall.append(f'Delete "$INSTDIR\\{literal(path)}"')
        directories.update(parent for parent in path.parents if parent != Path("."))
    for directory in sorted(directories, key=lambda path: (-len(path.parts), str(path))):
        uninstall.append(f'RMDir "$INSTDIR\\{literal(directory)}"')
    install_list, uninstall_list = work / "install.nsh", work / "uninstall.nsh"
    install_list.write_text("\n".join(install) + "\n", encoding="utf-8-sig")
    uninstall_list.write_text("\n".join(uninstall) + "\n", encoding="utf-8-sig")
    return install_list, uninstall_list


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--portable", type=Path, required=True)
    parser.add_argument("--portable-sha256", required=True)
    parser.add_argument("--makensis", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--version", required=True)
    args = parser.parse_args()
    archive, compiler = args.portable.resolve(strict=True), args.makensis.resolve(strict=True)
    output = args.output.resolve()
    if sha256(archive) != args.portable_sha256.lower():
        raise ValueError("The portable preview SHA-256 does not match")
    if output == archive or output.suffix.lower() != ".exe":
        raise ValueError("Choose a separate .exe output")
    if not args.version or any(char not in "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-+" for char in args.version):
        raise ValueError("The version must use a release label")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="native-setup-", dir=output.parent) as temporary:
        work = Path(temporary).resolve()
        stage = work / "payload"
        files = stage_archive(archive, stage)
        install, uninstall = write_payload_lists(stage, files, work)
        size = sum(stage.joinpath(*entry.parts).stat().st_size for entry in files)
        candidate = work / output.name
        subprocess.run([
            str(compiler), "/INPUTCHARSET", "UTF8", "/V3",
            f"/DOUTPUT={candidate}", f"/DRELEASE_NAME={args.version}",
            f"/DAPP_ICON={INSTALLER / 'src' / 'filesmate.ico'}",
            f"/DPAYLOAD_INSTALL={install}", f"/DPAYLOAD_UNINSTALL={uninstall}",
            f"/DSETTINGS_SEED={stage.joinpath(*SETTINGS_SEED.parts)}",
            f"/DPAYLOAD_KIB={(size + 1023) // 1024}",
            str(INSTALLER / "NativeLauncherPreview.nsi"),
        ], check=True)
        candidate.replace(output)
    print(json.dumps({
        "path": str(output), "version": args.version, "bytes": output.stat().st_size,
        "sha256": sha256(output), "payload_files": len(files),
    }))


if __name__ == "__main__":
    main()
