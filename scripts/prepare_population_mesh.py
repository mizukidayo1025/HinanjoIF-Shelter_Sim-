"""Extract the 2020 baseline and 2050 projection from MLIT's nationwide 500 m SHP ZIP."""

import argparse
import gzip
import hashlib
import io
import re
import struct
from decimal import Decimal
from pathlib import Path
from zipfile import ZipFile

FIELDS = ("MESH_ID", "PTN_2020", "PTN_2050")


def dbf_rows(stream):
    header = stream.read(32)
    count, header_size, record_size = struct.unpack_from("<IHH", header, 4)
    fields = {}
    offset = 1
    for _ in range((header_size - 33) // 32):
        field = stream.read(32)
        if len(field) != 32:
            raise ValueError("incomplete population DBF header")
        name = field[:11].split(b"\0")[0].decode("ascii")
        size = field[16]
        fields[name] = slice(offset, offset + size)
        offset += size
    if stream.read(1) != b"\r" or offset != record_size or not set(FIELDS) <= fields.keys():
        raise ValueError("unexpected MLIT population DBF schema")
    for _ in range(count):
        data = stream.read(record_size)
        if len(data) != record_size or data[:1] != b" ":
            raise ValueError("incomplete population DBF record")
        yield tuple(data[fields[name]].strip().decode("ascii") for name in FIELDS)


def population_cell(raw):
    if raw in {"", "-9999", "-9999.0000"}:
        return ""
    if not re.fullmatch(r"\d{1,6}(?:\.\d{1,5})?", raw):
        raise ValueError(f"unexpected population cell {raw!r}")
    # The producer uses fractional residents in its mesh allocation model.
    return str(Decimal(raw).quantize(Decimal("0.1")))


def prepare(archive, destination):
    with archive.open("rb") as stream:
        checksum = hashlib.file_digest(stream, "sha256").hexdigest()
    cells = {}
    conflicts = set()
    with ZipFile(archive) as japan:
        prefectures = sorted(
            name for name in japan.namelist() if re.search(r"_\d\d_SHP\.zip$", name)
        )
        if {int(name[-10:-8]) for name in prefectures} != set(range(1, 48)):
            raise ValueError("expected the complete Japan 500 m MLIT distribution")
        for name in prefectures:
            with ZipFile(io.BytesIO(japan.read(name))) as prefecture:
                (dbf,) = (file for file in prefecture.namelist() if file.endswith(".dbf"))
                with prefecture.open(dbf) as stream:
                    for mesh, base, future in dbf_rows(stream):
                        if not re.fullmatch(r"\d{8}[1-4]", mesh):
                            raise ValueError("invalid 500 m mesh identifier")
                        cell = population_cell(base), population_cell(future)
                        if cells.setdefault(mesh, cell) != cell:
                            conflicts.add(mesh)
    with (
        destination.open("wb") as stream,
        gzip.GzipFile(filename="", mode="wb", fileobj=stream, mtime=0) as output,
    ):
        output.write(f"MLIT-500M-R6,{checksum}\n".encode())
        for mesh, (base, future) in sorted(cells.items()):
            if mesh not in conflicts:
                output.write(f"{mesh},{base},{future}\n".encode())
    print(
        f"Validated {len(cells) - len(conflicts)} mesh cells; "
        f"withheld {len(conflicts)} conflicting cross-border cells"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    prepare(args.archive, args.destination)


if __name__ == "__main__":
    main()
