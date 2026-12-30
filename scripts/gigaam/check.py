"""Compare the vendored GigaAM sources with the official ones.

Run python scripts/gigaam/check.py in an x64 MSVC developer shell.
No models or GPU are needed.
"""

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import subprocess
import tarfile
import tempfile

HERE = Path(__file__).resolve().parent
VENDOR = HERE.parents[1] / "src-tauri/vendor/transcribe-cpp-sys"
ARCHIVE = next(VENDOR.glob("*.crate"))


def kernels(folder, namespace):
    # Compile the actual private functions without depending on ggml or a model.
    decoder = (folder / "decoder.cpp").read_text(encoding="utf-8")
    mel = (folder / "mel.cpp").read_text(encoding="utf-8")
    start = decoder.index("inline float sigmoidf")
    dots = decoder[start:decoder.index("}  // namespace", start)]
    header = (folder / "decoder.h").read_text(encoding="utf-8")
    first = "struct JointScreen {" if "struct JointScreen {" in header else "struct HostDecoderWeights {"
    types = header[header.index(first):header.index("// Read the predictor")]
    start = decoder.index("// One LSTM step (single batch)")
    greedy = decoder[start:decoder.index("// CTC greedy decode", start)]
    fft = mel.split("namespace {", 1)[1].split("}  // namespace", 1)[0]
    return f"namespace {namespace} {{\n{types}\n{dots}\n{greedy}\n{fft}\n}}\n"


def check(work):
    original = work / "original"
    original.mkdir()
    with tarfile.open(ARCHIVE) as archive:
        for source in (VENDOR / "gigaam").iterdir():
            member = f"{ARCHIVE.stem}/src/arch/gigaam/{source.name}"
            (original / source.name).write_bytes(archive.extractfile(member).read())
        for source in (VENDOR / "src").iterdir():
            member = f"{ARCHIVE.stem}/bindings/rust/sys/src/{source.name}"
            if archive.extractfile(member).read() != source.read_bytes():
                raise ValueError(f"{source} differs from the official archive")

    header = kernels(original, "reference") + kernels(VENDOR / "gigaam", "optimized")
    (work / "kernels.h").write_text(header, encoding="utf-8")

    def run(name, *flags):
        program = work / f"{name}.exe"
        subprocess.run(
            ["cl", "/nologo", "/utf-8", "/EHsc", "/std:c++17", "/O2", "/fp:precise", *flags,
             "/I.", f"/Fo{name}.obj", f"/Fd{name}.pdb", f"/Fe{program}", HERE / "check.cpp"],
            cwd=work, check=True,
        )
        return name, subprocess.run([program], cwd=work, check=True, stdout=subprocess.PIPE, text=True).stdout

    with ThreadPoolExecutor() as pool:
        jobs = [pool.submit(run, "native"), pool.submit(run, "sse2", "/DTEST_SSE_ONLY"),
                pool.submit(run, "asan", "/fsanitize=address", "/Zi")]
        for job in jobs:
            print(*job.result(), sep="\n")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        check(Path(directory))
