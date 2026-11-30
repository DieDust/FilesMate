# Contributing to FilesMate

Build and test the Windows x64 application using [the build instructions](docs/build.md). Keep each change focused and describe the checks you ran.

Use disposable files and a separate profile for file operations, indexing, and installer work. For UI changes check keyboard focus, narrow windows, and real text in the four supported languages. Live names, paths, and user labels are kept verbatim. Put interface text in the locale catalogs under `crates/settings/src/localization/` and use the same placeholders in each language.

Contributions use Apache-2.0. Record the source and license of imported dependencies and assets in [third-party notices](THIRD-PARTY-NOTICES.md).
