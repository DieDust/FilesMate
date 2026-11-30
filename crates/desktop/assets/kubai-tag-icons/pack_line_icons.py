"""Build the FilesMate tag icon pack and searchable index from the SVG files."""

import argparse
from pathlib import Path
import re
from xml.etree import ElementTree


ROOT = Path(__file__).resolve().parent
SVG_ROOT = "{http://www.w3.org/2000/svg}svg"
ICON_NAME = re.compile(r"[a-z0-9]+(?:-[a-z0-9]+)*")


def assemble():
    svg_directory = ROOT / "svg"
    index = ROOT / "line.tsv"
    catalog = {}
    for row in index.read_text(encoding="utf-8").splitlines():
        name, _, _, keywords = row.split("\t", 3)
        if not ICON_NAME.fullmatch(name) or name in catalog:
            raise ValueError(f"Invalid or duplicate icon name in {index.name}: {name!r}")
        catalog[name] = keywords
    files = {path.stem: path for path in svg_directory.glob("*.svg") if path.is_file()}
    if files.keys() != catalog.keys():
        missing = sorted(catalog.keys() - files.keys())
        extra = sorted(files.keys() - catalog.keys())
        raise ValueError(f"SVG files and catalog differ. Missing {missing}. Extra {extra}.")

    packed = bytearray()
    rows = []
    for name in sorted(catalog):
        path = files[name]
        svg = path.read_bytes()
        if ElementTree.fromstring(svg).tag != SVG_ROOT:
            raise ValueError(f"Expected an SVG document in {path.name}")
        rows.append(f"{name}\t{len(packed)}\t{len(svg)}\t{catalog[name]}\n")
        packed.extend(svg)
    return {"line.svgpack": bytes(packed), "line.tsv": "".join(rows).encode("utf-8")}, len(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--check", action="store_true")
    action.add_argument("--output-dir", type=Path, metavar="DIRECTORY")
    args = parser.parse_args()
    generated, count = assemble()
    if args.check:
        changed = [name for name, data in generated.items() if (ROOT / name).read_bytes() != data]
        if changed:
            parser.exit(1, f"Generated files differ: {', '.join(changed)}\n")
        print(f"Verified {count} SVGs against line.svgpack and line.tsv.")
        return

    args.output_dir.mkdir(parents=True)
    for name, data in generated.items():
        (args.output_dir / name).write_bytes(data)
    print(f"Wrote {count} icons and their index to {args.output_dir}")


if __name__ == "__main__":
    main()
