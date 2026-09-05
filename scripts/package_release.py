#!/usr/bin/env python3

import argparse
import gzip
import os
import shutil
import stat
import tarfile
import tempfile
import zipfile
from pathlib import Path


ZIP_EPOCH = (1980, 1, 1, 0, 0, 0)


def members(root: Path) -> list[tuple[Path, str]]:
    paths = [root, *root.rglob("*")]
    paths.sort(key=lambda path: (path != root, path.relative_to(root).as_posix()))
    result = []
    for path in paths:
        if path.is_symlink() or not (path.is_dir() or path.is_file()):
            raise ValueError(f"release input contains an unsupported file: {path}")
        relative_path = path.relative_to(root)
        relative = "" if relative_path == Path(".") else relative_path.as_posix()
        name = root.name if not relative else f"{root.name}/{relative}"
        result.append((path, name))
    return result


def normalized_mode(path: Path) -> int:
    if path.is_dir():
        return 0o755
    executable = path.suffix.lower() == ".exe" or path.stat().st_mode & 0o111
    return 0o755 if executable else 0o644


def write_tar_gz(root: Path, output: Path) -> None:
    with output.open("wb") as raw:
        with gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0, compresslevel=9) as zipped:
            with tarfile.open(fileobj=zipped, mode="w", format=tarfile.USTAR_FORMAT) as archive:
                for path, name in members(root):
                    info = tarfile.TarInfo(name=f"{name}/" if path.is_dir() else name)
                    info.uid = 0
                    info.gid = 0
                    info.uname = ""
                    info.gname = ""
                    info.mtime = 0
                    info.mode = normalized_mode(path)
                    if path.is_dir():
                        info.type = tarfile.DIRTYPE
                        archive.addfile(info)
                    else:
                        info.type = tarfile.REGTYPE
                        info.size = path.stat().st_size
                        with path.open("rb") as source:
                            archive.addfile(info, source)


def write_zip(root: Path, output: Path) -> None:
    with zipfile.ZipFile(output, mode="w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for path, name in members(root):
            directory = path.is_dir()
            info = zipfile.ZipInfo(f"{name}/" if directory else name, date_time=ZIP_EPOCH)
            info.create_system = 3
            info.external_attr = (stat.S_IFDIR if directory else stat.S_IFREG) << 16
            info.external_attr |= normalized_mode(path) << 16
            if directory:
                info.external_attr |= 0x10
                info.compress_type = zipfile.ZIP_STORED
                archive.writestr(info, b"")
            else:
                info.compress_type = zipfile.ZIP_DEFLATED
                info.compress_level = 9
                info.file_size = path.stat().st_size
                with path.open("rb") as source, archive.open(info, mode="w") as target:
                    shutil.copyfileobj(source, target)


def package(root: Path, output: Path, archive_format: str) -> None:
    if archive_format not in {"tar.gz", "zip"}:
        raise ValueError(f"unsupported release archive format: {archive_format}")
    if not root.is_dir() or root.is_symlink():
        raise ValueError(f"release input is not a directory: {root}")
    root_identity = root.resolve()
    output_identity = output.parent.resolve() / output.name
    if output_identity == root_identity or root_identity in output_identity.parents:
        raise ValueError(f"release output is inside its input: {output}")
    output.parent.mkdir(parents=True, exist_ok=True)
    descriptor, stage_name = tempfile.mkstemp(prefix=f".{output.name}.", dir=output.parent)
    os.close(descriptor)
    stage = Path(stage_name)
    stage.chmod(0o644)
    try:
        if archive_format == "tar.gz":
            write_tar_gz(root, stage)
        else:
            write_zip(root, stage)
        with stage.open("r+b") as archive:
            os.fsync(archive.fileno())
        os.replace(stage, output)
    finally:
        stage.unlink(missing_ok=True)


def main() -> None:
    parser = argparse.ArgumentParser(description="build a deterministic release archive")
    parser.add_argument("--format", required=True, choices=("tar.gz", "zip"))
    parser.add_argument("root", type=Path)
    parser.add_argument("output", type=Path)
    arguments = parser.parse_args()
    package(arguments.root, arguments.output, arguments.format)


if __name__ == "__main__":
    main()
