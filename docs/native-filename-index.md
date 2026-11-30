# Filename search on Windows

Build the desktop with `native-search-default` to enable the Rust filename index for the search launcher and the full search page. Set the indexed drives or folders under **Settings → Search and index**.

## Building and updating the index

FilesMate keeps a local index for each configured source. For a whole NTFS volume, it can enumerate filenames through a volume handle when Windows grants access. It checks directory identity and access before indexing and avoids descending through junctions and other reparse points. Ordinary directory enumeration covers sources where the volume query is unavailable.

When the index can read the NTFS change journal, it saves a cursor alongside the volume and journal identities. After downtime, FilesMate reuses the saved index and applies changes from that cursor. A replay batch commits its updates together with the new cursor. The previous committed index remains searchable while reconciliation runs.

If the journal no longer contains the saved position, FilesMate establishes a fresh baseline. It can use the NTFS layout where available and otherwise checks directories. Recovery reconciles changes after the baseline starts before publishing the new cursor.

Background work batches changes and defers non-urgent writes. Pending filename changes can be searched in memory while the writer groups updates. Sources that share a storage volume use the same writer queue.

## Document contents

The full search page supports filename search, combined search, and contents-only search. Content search reads supported documents on demand and marks the results when some documents could not be checked. This lets filename indexing operate independently of document reads.

## Inspecting a standalone snapshot

Build the command-line tool to inspect a local test folder.

```powershell
cargo build --locked --release -p fm-index --features experimental-native-filename-index --bin filesmate-native-index
$source = 'C:\FilesMateSample\documents'
$index = 'C:\FilesMateSample\index'
target\release\filesmate-native-index.exe build-directory $source $index
target\release\filesmate-native-index.exe query $index 'report'
```

[Windows build guide](build.md)
