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

The Windows release account can also sign locally. The local signing key uses Windows DPAPI in the release account. The public key is part of the application image. Keep the publisher key available for future releases.

```powershell
cargo run --locked --manifest-path installer/tools/Cargo.toml -- sign-update <tag> <installer.exe> FilesMate-Update-x64.json --notes <release-notes.md>
```

To try the desktop build in a disposable profile, place a text file named `.filesmate-portable` containing `FilesMate portable v1` beside the executable. Launch from that writable folder. Settings and other profile files are written to the adjacent `FilesMateData` directory.

## Runtime components

The launcher runs the FilesMate filename index inside the Rust desktop executable. The distribution also contains the Rust index worker, the NTFS read service, the native shell menu host, PDFium and the preview helpers.

```powershell
cargo build --locked --release --target x86_64-pc-windows-msvc -p fm-index --bin filesmate-index-worker
cargo build --locked --release --target x86_64-pc-windows-msvc -p fm-platform-windows --bin fm-shell-menu-host --bin filesmate-ntfs-service
```

The NSIS recipes are under `installer/`. The Rust release tool stages the application, exercises the desktop and portable profiles, and builds the Rust setup worker with the verified package manifest embedded. NSIS 3 provides the installer and uninstaller windows. The worker verifies ownership and applies the installation, update, rollback, and uninstall transactions. Setup and uninstall preserve the user's profile and files outside the verified ownership record.

```powershell
rustup target add i686-pc-windows-msvc
cargo run --locked --manifest-path installer/tools/Cargo.toml -- release --source . --cargo-output <cargo-release-directory> --vc-runtime <vcruntime140.dll> --makensis <makensis.exe> --stage <new-stage-directory> --out <new-output-directory> --version <version> --update-channel
```

For a local installer alone, pass `--installer-only` and omit `--update-channel`. For interactive smoke testing on a Windows desktop with CUA Driver running, pass `--cua-driver <cua-driver.exe>`. To package an existing verified stage, use the same tool's `nsis` command.

```powershell
cargo run --locked --manifest-path installer/tools/Cargo.toml -- nsis --package <staged-directory> --makensis <makensis.exe> --output <installer.exe>
```

The stage contains `application/` and `setup/PackageManifest.json`. Set `search_engine` to `filesmate-native-filename-v1` in the manifest. Run startup, live search and normal-exit checks with the staged desktop build and a disposable profile. Record that evidence, including `native_index_smoke_passed`, in `setup/HostReceipt.json`. The release tool validates the manifest, payload and receipt before writing the installer. The distribution includes the pinned Media Foundation waveform worker and the x64 and x86 Rust Office preview workers. [Runtime inputs](../installer/runtime/README.md)

Include the project license and notice, the dependency license inventory, and the Unicode pinyin data notice in `application/licenses/`. Use the license accompanying the NSIS compiler in the installer distribution. Keep the PDFium notices alongside its runtime as described in [Third-party notices](../THIRD-PARTY-NOTICES.md).

For upgrade testing, use the preceding distributed installer to seed a disposable installation at a custom path. Verify that setup waits for the file manager, search launcher and old index host to exit before it replaces their files. Launch the upgraded app and test filename search across two fixture roots. Change, rename and delete fixture files while the launcher runs. Check that preferences are preserved and that retirement is confined to verified private legacy cache files.

## Check changes

```powershell
cargo test --locked -p fm-settings localization::
cargo test --locked -p fm-operations --lib -- --test-threads=1 cross_move_tests:: history_cross_volume_refusal
cargo test --locked -p fm-application --lib -- --test-threads=1 inbound_move::tests:: file_drop:: operation_progress:: copy_pause_runtime::tests::
cargo test --locked -p fm-platform-windows --lib -- --test-threads=1 native_drag::tests::p0_ native_drag::inbound_receipt_tests::
cargo test --locked --manifest-path installer/setup/Cargo.toml
cargo test --locked --release -p fm-index --features experimental-native-filename-index --lib native_filename_index::
cargo test --locked --release -p filesmate-rust --features "native-search-default,experimental-compact-hot-display,c-folder-cover-v4" --test bookmark_mixed_order
```

Use a disposable profile and sample files for manual UI checks. Test translated labels at narrow widths, test keyboard navigation, and keep settings, indexes, and screenshots with personal data out of Git.

### Moving between drives

Windows CI exercises staging, verification, cancellation, conflicts, Recycle Bin receipts and history on NTFS. The single-drive tests select the cross-volume branch inside the test binary. The two-drive tests use real routing and need another fixed NTFS volume with a working Recycle Bin. Report their results separately.

For a manual run, set `FM_CROSS_TEST_BASE` to a newly created, empty test directory on a different volume from `TEMP`. Put a plain ASCII file called `.filesmate-test-root` containing `filesmate-cross-move` in that directory. The cases verify distinct volume IDs before moving any sample. Keep failed fixtures for inspection. No test needs to empty the Recycle Bin.

```powershell
cargo test --locked -p fm-operations --lib two_real_volumes_both_directions -- --ignored --test-threads=1
cargo test --locked -p fm-application --lib incoming_move_real_second_volume_capture -- --ignored --test-threads=1
```

In the portable build, check cut and paste and Shift-drag in both directions. A plain drag across drives should copy. Verify the source still exists after a refused move. For successful moves, check contents, alternate streams, permissions and empty folders, then restart and try Undo and Redo. Check the progress and failure cards in all four languages.
