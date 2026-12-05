# Build FilesMate on Windows

Use Windows 11 x64, a recent Rust MSVC toolchain, and the Visual Studio C++ build tools with a Windows SDK. Open an x64 Developer PowerShell so the linker, C++ compiler, and `rc.exe` are available.

```powershell
rustup target add x86_64-pc-windows-msvc
cargo build --locked --release --target x86_64-pc-windows-msvc -p filesmate-rust --features "native-search-default,experimental-compact-hot-display,c-folder-cover-v4"
```

The executable is written to `target/x86_64-pc-windows-msvc/release/filesmate-rust.exe`. Set `FILESMATE_RELEASE_VERSION` before building to embed a release version in the Windows resources.

## Package a Windows release on GitHub

Run **Package Windows releases** with an existing release tag from the Actions tab. The workflow compiles the tag, builds the NSIS installer and portable ZIP, then tests filename search, the extracted portable profile, and the installed payload on a Windows runner. Both packages and `SHA256SUMS.txt` are available as workflow artifacts. Select **Attach both verified packages to the existing GitHub Release** to publish the files and the tagged `release-notes/<version>.md` together. The release labels the executable **Windows x64 Installer**, and the filename is compatible with the in-app updater in older builds.

[Package Windows releases](https://github.com/DieDust/FilesMate/actions/workflows/package-windows.yml) · [Runtime inputs](../installer/runtime/README.md)

Installers can be fetched through a mirror after FilesMate verifies the installer size and SHA-256 from GitHub or the signed update record. To let a mirror provide the version check as well, publish `FilesMate-Update-x64.json` on the prerelease named `update-channel`, after attaching the versioned installer. The **Attach** job refreshes this record when the `FILESMATE_UPDATE_SIGNING_SEED` Actions secret contains the Base64-encoded Ed25519 seed matching the public key in `crates/desktop/src/updates/publisher-ed25519.pub`.

The Windows release account can also sign locally with `python installer/build/Sign-Update.py sign <tag> <installer.exe> FilesMate-Update-x64.json --notes <release-notes.md>`. The local signing key uses Windows DPAPI in the release account. The public key is part of the application image. Keep the publisher key available for future releases.

To try the desktop build in a disposable profile, place a text file named `.filesmate-portable` containing `FilesMate portable v1` beside the executable. Launch from that writable folder. Settings and other profile files are written to the adjacent `FilesMateData` directory.

## Runtime components

The launcher runs the FilesMate filename index inside the Rust desktop executable. The distribution also contains the Rust index worker, the native shell menu host, PDFium and the preview helpers.

```powershell
cargo build --locked --release --target x86_64-pc-windows-msvc -p fm-index --bin filesmate-index-worker
cargo build --locked --release --target x86_64-pc-windows-msvc -p fm-platform-windows --bin fm-shell-menu-host
```

The NSIS script is under `installer/`. Its packaging script takes a staged application and a verified package manifest. Pass your own stage directory and an NSIS 3 compiler.

```powershell
python installer/build/Build-Nsis.py --package <staged-directory> --makensis <path-to-makensis.exe> --output <installer.exe>
```

The stage contains `application/` and `setup/PackageManifest.json`. Set `search_engine` to `filesmate-native-filename-v1` in the manifest. Run startup, live search and normal-exit checks with the staged desktop build and a disposable profile. Record that evidence, including `native_index_smoke_passed`, in `setup/HostReceipt.json`. The packaging script validates the manifest, payload and receipt before writing the installer. The distribution includes the native Media Foundation waveform and Office preview workers. A full build from source also requires the corresponding worker projects and build steps.

Include the project license and notice, the dependency license inventory, and the Unicode pinyin data notice in `application/licenses/`. Use the license accompanying the NSIS compiler in the installer distribution. Keep the PDFium notices alongside its runtime as described in [Third-party notices](../THIRD-PARTY-NOTICES.md).

For upgrade testing, use the preceding distributed installer to seed a disposable installation at a custom path. Verify that setup waits for the file manager, search launcher and old index host to exit before it replaces their files. Launch the upgraded app and test filename search across two fixture roots. Change, rename and delete fixture files while the launcher runs. Check that preferences are preserved and that retirement is confined to verified private legacy cache files.

## Check changes

```powershell
cargo test --locked -p fm-settings localization::
cargo test --locked --release -p fm-index --features experimental-native-filename-index --lib native_filename_index::
cargo test --locked --release -p filesmate-rust --features "native-search-default,experimental-compact-hot-display,c-folder-cover-v4" --test bookmark_mixed_order
```

Use a disposable profile and sample files for manual UI checks. Test translated labels at narrow widths, test keyboard navigation, and keep settings, indexes, and screenshots with personal data out of Git.
