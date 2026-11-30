# Windows installer inputs

The three preview helpers are the prebuilt Media Foundation waveform worker and the two Office preview workers shipped with Polish236. `preview-support.json` pins their SHA-256 digests. The release build verifies each helper before staging it.

The workflow builds the Rust desktop, filename index worker, and shell menu host from the selected source tag. It obtains PDFium from its pinned upstream archive and includes the provider's license and notices. It takes the x64 Microsoft Visual C++ runtime from the installed Visual Studio redistributable directory.
