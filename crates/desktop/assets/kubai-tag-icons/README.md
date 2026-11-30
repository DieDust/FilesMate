# Kubai Icons in the FilesMate tag picker

The FilesMate tag picker embeds 1,285 Kubai line icons. The individual files in [`svg/`](svg/) contain the exact SVGs in the release, including [the tag icon](svg/tag.svg).

- `line.svgpack` holds the concatenated SVGs embedded in the desktop executable.
- `line.tsv` records the icon name, byte offset, byte length, and search keywords. Keep the icon names sorted and the filenames in `svg/` consistent with the names in the index.

Use Python 3 to check that the SVGs reproduce both embedded files byte for byte. Run these commands from this directory.

```text
python pack_line_icons.py --check
python pack_line_icons.py --output-dir regenerated
```

After editing the SVGs or the catalog, copy both generated files from `regenerated/` into this directory and run the check again.

The icons are by Kubai087 and the Kubai Icons contributors. They retain the [MIT license](LICENSE). [Upstream line icon definitions](https://github.com/kubai087/kubai-icons/tree/v2.1.0/icons-line) · [Upstream icon license scope](https://github.com/kubai087/kubai-icons/blob/v2.1.0/LICENSING.md#the-icons-mit)
