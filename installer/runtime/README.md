# Windows installer inputs

The distribution includes the Media Foundation waveform worker from Polish236. The release build verifies its SHA-256 against `preview-support.json`.

The workflow builds the Rust desktop, filename index worker, and shell menu host from the selected source tag. It compiles the Office preview worker for both x64 and x86 from `crates/office-preview-worker`. Each worker can host the matching Windows Office preview component installed by Microsoft Office or WPS. The workflow obtains PDFium from its pinned upstream archive and includes the provider's license and notices. It takes the x64 Microsoft Visual C++ runtime from the installed Visual Studio redistributable directory.
