#!/usr/bin/env python3
"""Build tessera-llvm, the LLVM helper of the native runtime package.

    python3 runtime/native_llvm/build.py [--clang] [--archive FILE] [--attest]

Prints the path of the helper, target/tessera-llvm/KEY/tessera-llvm. KEY covers
everything the helper is made from, so a current helper is not rebuilt. The
first build streams a 1.2 GB LLVM release and keeps only what it needs until
the helper is linked. Nothing outside target/ is written.

--clang also keeps the release's clang there, for the parity test.
--archive uses a downloaded release instead of the network; its digest is still
checked. --attest also verifies GitHub's build attestation with `gh`, which
needs the whole archive on disk while it runs.

The release's own clang and lld build the helper against the glibc and GCC
libraries of Ubuntu 22.04, so the result does not depend on this host's
compiler and runs with glibc 2.34 or later. Needs python3, tar, zstd and, for
the release's clang, libstdc++ and zlib.
"""
import argparse, fcntl, hashlib, os, pathlib, shutil, subprocess, sys, tempfile, urllib.request

HERE = pathlib.Path(__file__).resolve().parent
VERSION = "23.1.8"
ARCHIVE = f"LLVM-{VERSION}-Linux-X64.tar.zst"
RELEASE = f"https://github.com/llvm/llvm-project/releases/download/llvmorg-{VERSION}/{ARCHIVE}"
ARCHIVE_SHA256 = "d14d3b1a4aa77813d489e79ea27c9dd8f9d560f6be416ece307dffaf8e3a4c0b"

# The release pocket of Ubuntu 22.04, whose files do not change.
UBUNTU = "https://archive.ubuntu.com/ubuntu/pool/main/"
PACKAGES = {
    "g/glibc/libc6_2.35-0ubuntu3_amd64.deb": "ea9a27e0ebdd0cfc9c750d94f8074f3a35d1f97dcc77ae04c370fb498a6b6db2",
    "g/glibc/libc6-dev_2.35-0ubuntu3_amd64.deb": "cc37cab5c60bcfe4bbf289a8002f369949a41ed46e8b51a0503a001099370c56",
    "g/gcc-11/libgcc-11-dev_11.2.0-19ubuntu1_amd64.deb": "adae5a301c7899c1bce8ae26b5423716a47e516df25c09d6d536607bc34853bc",
    "g/gcc-11/libstdc++-11-dev_11.2.0-19ubuntu1_amd64.deb": "9bf057085dbce0f9b06157df34ca55819d8f5c0262cd7de1eac7515b5138a8a2",
    "l/linux/linux-libc-dev_5.15.0-25.25_amd64.deb": "1b2a93020593c9e94a25f750ce442da5a6e8ff48a20f52cec92dfc3fa35336d8",
}

COMPILE = ["-O2", "-ffunction-sections", "-fPIE"]
CXX = ["-std=c++17", "-Wall", "-Werror", "-fno-rtti", "-fno-exceptions", "-D_GNU_SOURCE",
       "-D__STDC_CONSTANT_MACROS", "-D__STDC_LIMIT_MACROS"]
LINK = ["-pie", "-s", "-static-libstdc++", "-static-libgcc", "-Wl,--gc-sections", "-Wl,-O2",
        "-Wl,--icf=safe", "-Wl,-z,relro,-z,now", "-Wl,--build-id=none"]
LIBRARIES = ["passes", "x86codegen", "x86desc", "x86info", "x86asmparser", "asmparser"]

# locate.rs computes the same key from the same files in the same order.
SOURCES = ["build.py", "tessera_llvm.cpp", "no_compression.c"]


def key():
    digest = hashlib.sha256()
    for name in SOURCES:
        data = (HERE / name).read_bytes()
        digest.update(len(data).to_bytes(8, "little") + data)
    return digest.hexdigest()[:16]


def check(name, found, expected):
    if found != expected:
        sys.exit(f"{name}: sha256 is {found}, expected {expected}")


def unpack_release(source, root, clang):
    """Extract the needed files while hashing, without storing the archive."""
    members = ["lib/libLLVM*.a", "include/llvm/*", "include/llvm-c/*", "bin/llvm-config",
               "bin/clang-23", "bin/lld", "bin/ld.lld", "lib/clang/*"]
    root.mkdir()
    zstd = subprocess.Popen(["zstd", "-dc", "--long=30"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    tar = subprocess.Popen(["tar", "-x", "-C", root, "--strip-components=1", "--wildcards",
                            *(f"*/{m}" for m in members)], stdin=zstd.stdout)
    zstd.stdout.close()
    digest = hashlib.sha256()
    with source as stream, zstd.stdin as sink:
        while block := stream.read(1 << 20):
            digest.update(block)
            sink.write(block)
    if zstd.wait() or tar.wait():
        sys.exit("could not unpack the LLVM release")
    # Nothing from the archive has run yet.
    check(ARCHIVE, digest.hexdigest(), ARCHIVE_SHA256)


def unpack_package(path, digest, root):
    """A .deb is an `ar` archive holding data.tar.zst."""
    with urllib.request.urlopen(UBUNTU + path) as response:
        data = response.read()
    check(path, hashlib.sha256(data).hexdigest(), digest)
    at = 8
    while at < len(data):
        name = data[at:at + 16].decode().strip().rstrip("/")
        size = int(data[at + 48:at + 58])
        at += 60
        if name == "data.tar.zst":
            tar = subprocess.run(["zstd", "-dc"], input=data[at:at + size], stdout=subprocess.PIPE, check=True).stdout
            subprocess.run(["tar", "-x", "-C", root], input=tar, check=True)
            return
        at += size + size % 2
    sys.exit(f"{path}: no data.tar.zst")


def compile_helper(llvm, sysroot, work, out):
    gcc = sysroot / "usr/lib/gcc/x86_64-linux-gnu/11"
    clang = [llvm / "bin/clang-23", "--target=x86_64-linux-gnu", f"--sysroot={sysroot}", f"--gcc-install-dir={gcc}"]
    paths = [f"-ffile-prefix-map={HERE}=.", f"-ffile-prefix-map={llvm}=llvm"]
    subprocess.run([*clang, *COMPILE, *paths, "-fno-builtin", "-c", HERE / "no_compression.c",
                    "-o", work / "no_compression.o"], check=True)
    subprocess.run([*clang, "--driver-mode=g++", *COMPILE, *CXX, *paths, "-isystem", llvm / "include", "-c",
                    HERE / "tessera_llvm.cpp", "-o", work / "tessera_llvm.o"], check=True)
    config = [llvm / "bin/llvm-config", "--link-static", "--libs", *LIBRARIES]
    libraries = subprocess.run(config, check=True, capture_output=True, text=True).stdout.split()
    subprocess.run([*clang, "--driver-mode=g++", "-fuse-ld=lld", *LINK, "-o", out, work / "tessera_llvm.o",
                    work / "no_compression.o", f"-L{llvm / 'lib'}", "-Wl,--start-group", *libraries,
                    "-Wl,--end-group", "-lm"], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--clang", action="store_true", help="also keep the release's clang")
    parser.add_argument("--archive", type=pathlib.Path, help="use this copy of the release")
    parser.add_argument("--attest", action="store_true", help="verify the build attestation with gh")
    parser.add_argument("--key", action="store_true", help="print the cache key and stop")
    options = parser.parse_args()
    if options.key:
        print(key())
        return
    cache = HERE.parents[1] / "target/tessera-llvm"
    cache.mkdir(parents=True, exist_ok=True)
    final = cache / key()
    lock = open(cache / "lock", "w")
    fcntl.flock(lock, fcntl.LOCK_EX)
    helper = final / "tessera-llvm"
    if helper.is_file() and (not options.clang or (final / "llvm/bin/clang-23").is_file()):
        print(helper)
        return
    # A failed or killed build leaves only this directory, never a helper.
    with tempfile.TemporaryDirectory(dir=cache, prefix="build-") as scratch:
        scratch = pathlib.Path(scratch)
        sysroot = scratch / "sysroot"
        sysroot.mkdir()
        for path, digest in PACKAGES.items():
            unpack_package(path, digest, sysroot)
        # Point absolute links, such as the loader's, into the sysroot.
        for link in sysroot.rglob("*"):
            if link.is_symlink() and link.readlink().is_absolute():
                target = os.path.relpath(sysroot / link.readlink().relative_to("/"), link.parent)
                link.unlink()
                link.symlink_to(target)
        archive = options.archive
        print(f"reading {archive or RELEASE}", file=sys.stderr)
        if options.attest:
            if not archive:
                archive = scratch / ARCHIVE
                with urllib.request.urlopen(RELEASE) as response, open(archive, "wb") as file:
                    shutil.copyfileobj(response, file, 1 << 20)
            subprocess.run(["gh", "attestation", "verify", archive, "--repo", "llvm/llvm-project",
                            "--source-ref", f"refs/tags/llvmorg-{VERSION}"], check=True, stdout=sys.stderr)
        source = open(archive, "rb") if archive else urllib.request.urlopen(RELEASE)
        unpack_release(source, scratch / "llvm", options.clang)
        ready = scratch / "ready"
        ready.mkdir()
        compile_helper(scratch / "llvm", sysroot, scratch, ready / "tessera-llvm")
        # Packages may hard link this file, so protect it from being edited.
        (ready / "tessera-llvm").chmod(0o555)
        if options.clang:
            (ready / "llvm/bin").mkdir(parents=True)
            shutil.move(scratch / "llvm/bin/clang-23", ready / "llvm/bin/clang-23")
            shutil.move(scratch / "llvm/lib/clang", ready / "llvm/lib/clang")
        if final.exists():
            final.rename(scratch / "replaced")
        ready.rename(final)
    print(helper)


if __name__ == "__main__":
    main()
