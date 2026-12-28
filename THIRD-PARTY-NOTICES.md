# Third-party notices

FilesMate's original code is licensed under [Apache-2.0](LICENSE). Third-party code, assets, and data retain the terms listed below.

## Source components and assets

| Component | Use and license |
| --- | --- |
| GPUI 0.2.2 | Zed's UI framework, adapted for FilesMate. [Upstream GPUI package](https://crates.io/crates/gpui/0.2.2) · [Apache-2.0](vendor/gpui/LICENSE-APACHE) |
| AccessKit Windows 0.35.1 | Windows accessibility adapter, adapted for FilesMate. [Upstream AccessKit package](https://crates.io/crates/accesskit_windows/0.35.1) · [MIT](vendor/accesskit_windows/LICENSE-MIT) or [Apache-2.0](vendor/accesskit_windows/LICENSE-APACHE) |
| Kubai Icons | 1,285 line icons embedded in the tag picker. Copyright 2026 Kubai087 and the Kubai Icons contributors. [Individual SVG files and pack instructions](crates/desktop/assets/kubai-tag-icons/README.md) · [Upstream icon licensing](https://github.com/kubai087/kubai-icons/blob/v2.1.0/LICENSING.md#the-icons-mit) · [MIT](crates/desktop/assets/kubai-tag-icons/LICENSE) |
| Unicode Character Database 15.1.0 | The launcher, alphabetical navigation and mixed Chinese/Latin name ordering share the Unihan Mandarin readings. [Data and permission notice](crates/directory/UNICODE-ALPHABET-LICENSE.txt) |
| Unicode Character Database 17.0.0 | Unihan supplies additional initials for alphabetical navigation and name ordering. [Unihan documentation](https://www.unicode.org/reports/tr38/tr38-39.html#kMandarin) · [Unicode-3.0](crates/directory/UNICODE-ALPHABET-LICENSE.txt) |
| SQLite and Rust dependencies | FilesMate uses SQLite through `rusqlite`. [SQLite copyright](https://www.sqlite.org/copyright.html) · [Cargo.lock](Cargo.lock) pins the Rust workspace dependencies. The compiled distribution carries their license texts and references in `licenses/Rust-crate-notices.txt`. |

## Distributed components

Paths below are relative to the FilesMate executable, after installation or extraction.

| Component | Source and notices |
| --- | --- |
| PDFium 157.0.8100.0 | PDF rendering in the preview pane. `pdf-engine/notices/` contains the build provenance and PDFium and dependency licenses. [PDFium license](https://pdfium.googlesource.com/pdfium/+/refs/heads/main/LICENSE) · [Pinned binary release](https://github.com/bblanchon/pdfium-binaries/releases/tag/chromium%2F8100) |
| Microsoft Visual C++ Runtime | `vcruntime140.dll` is the Microsoft runtime used by the bundled native components. [Microsoft redistributable documentation](https://learn.microsoft.com/en-us/cpp/windows/determining-which-dlls-to-redistribute) |
| NSIS 3.13 | The installer uses NSIS with LZMA compression. [NSIS license and notices](installer/NSIS-COPYING.txt) · [NSIS source release](https://sourceforge.net/projects/nsis/files/NSIS%203/3.13/) |

## libwebp

Google libwebp is linked into FilesMate for WebP image compression.

[Upstream source](https://chromium.googlesource.com/webm/libwebp/) · [libwebp-sys bindings](https://crates.io/crates/libwebp-sys/0.14.4)

```text
Copyright (c) 2010, Google Inc. All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

  * Redistributions of source code must retain the above copyright
    notice, this list of conditions and the following disclaimer.

  * Redistributions in binary form must reproduce the above copyright
    notice, this list of conditions and the following disclaimer in
    the documentation and/or other materials provided with the
    distribution.

  * Neither the name of Google nor the names of its contributors may
    be used to endorse or promote products derived from this software
    without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

Additional IP Rights Grant (Patents)
------------------------------------

"These implementations" means the copyrightable works that implement the WebM
codecs distributed by Google as part of the WebM Project.

Google hereby grants to you a perpetual, worldwide, non-exclusive, no-charge,
royalty-free, irrevocable (except as stated in this section) patent license to
make, have made, use, offer to sell, sell, import, transfer, and otherwise
run, modify and propagate the contents of these implementations of WebM, where
such license applies only to those patent claims, both currently owned by
Google and acquired in the future, licensable by Google that are necessarily
infringed by these implementations of WebM. This grant does not include claims
that would be infringed only as a consequence of further modification of these
implementations. If you or your agent or exclusive licensee institute or order
or agree to the institution of patent litigation or any other patent
enforcement activity against any entity (including a cross-claim or
counterclaim in a lawsuit) alleging that any of these implementations of WebM
or any code incorporated within any of these implementations of WebM
constitute direct or contributory patent infringement, or inducement of
patent infringement, then any patent rights granted to you under this License
for these implementations of WebM shall terminate as of the date such
litigation is filed.
```

## Oxipng

[Upstream source](https://github.com/oxipng/oxipng)

```text
The MIT License (MIT)
Copyright (c) 2016 Joshua Holmer

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files (the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies
of the Software, and to permit persons to whom the Software is furnished to do
so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Quantizr

[Upstream source](https://github.com/DarthSim/quantizr)

```text
MIT License

Copyright (c) 2017 Sergey Alexandrovich

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
