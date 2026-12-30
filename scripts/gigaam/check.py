"""Check the optional GigaAM patch in an x64 MSVC developer shell.

Run python scripts/gigaam/check.py PATH_TO_TRANSCRIBE_CPP_SYS_0_6_0
The registry source remains untouched. No models or GPU are needed.
"""

import argparse
import hashlib
from pathlib import Path
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
PATCH = HERE / "transcribe-cpp-sys-0.6.0.patch"
SOURCE = Path("src/arch/gigaam")
EXPECTED = {
    "decoder.cpp": "42518668fefcb13cb36bbf73a6828b642977ce5a1eb58f50b2ad32104cef44f2",
    "mel.cpp": "f5b67e56e8dd09a3e5f78c586aa1fdd8140d2abf7a03f3a63a784824ed52aca8",
    "encoder.cpp": "41b38981737a47208f718b272b0c24437184be578dc5607df5f19f1d45822558",
    "encoder.h": "a111e1fcccadb055138e66735e7c542d47d26d0ba26befcf4f714c957605d288",
}


def kernels(folder, namespace):
    # Compile the actual private functions without depending on ggml or a model.
    decoder = (folder / "decoder.cpp").read_text(encoding="utf-8")
    mel = (folder / "mel.cpp").read_text(encoding="utf-8")
    start = decoder.index("#if !TRANSCRIBE_HAS_BLAS", decoder.index("namespace {"))
    dots = decoder[start:decoder.index("}  // namespace", start)]
    fft = mel.split("namespace {", 1)[1].split("}  // namespace", 1)[0]
    return f"namespace {namespace} {{\n{dots}\n{fft}\n}}\n"


def check(crate, work):
    original = crate / SOURCE
    candidate = work / SOURCE
    candidate.mkdir(parents=True)
    for name, digest in EXPECTED.items():
        data = (original / name).read_bytes()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError(f"Expected unmodified transcribe-cpp-sys 0.6.0 {name}")
        (candidate / name).write_bytes(data)

    with PATCH.open("rb") as patch:
        subprocess.run(["git", "apply", "--no-index", "-"], cwd=work, stdin=patch, check=True)
    header = kernels(original, "reference") + kernels(candidate, "optimized")
    (work / "kernels.h").write_text(header, encoding="utf-8")
    for flags in ([], ["/DTEST_SSE_ONLY"]):
        subprocess.run(
            ["cl", "/nologo", "/utf-8", "/EHsc", "/std:c++17", "/O2", "/fp:precise",
             *flags, "/I.", HERE / "check.cpp"],
            cwd=work, check=True,
        )
        subprocess.run([work / "check.exe"], cwd=work, check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("crate", type=Path)
    with tempfile.TemporaryDirectory() as directory:
        check(parser.parse_args().crate, Path(directory))
