"""Run from the repository root after cargo build --release."""
import json
import subprocess
from pathlib import Path


def request(server, method, **params):
    message = {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
    body = json.dumps(message, ensure_ascii=False).encode()
    server.stdin.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
    server.stdin.flush()
    header = server.stdout.readline()
    length = int(header.split(b":", 1)[1])
    if server.stdout.readline() != b"\r\n":
        raise RuntimeError("expected end of headers")
    reply = json.loads(server.stdout.read(length))
    if "error" in reply:
        raise RuntimeError(reply["error"])
    return reply["result"]


def main():
    spec = Path("examples/top-three-seven.spec").read_text()
    with subprocess.Popen(
        ["target/release/tessera", "serve"], stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as server:
        reference = request(
            server, "tessera/synthesize", spec=spec, strategy="local", certify="selection"
        )
        base = reference["revision"]
        candidate = request(
            server, "tessera/synthesize", revision=base, spec=spec, certify="selection"
        )
        revision = candidate["revision"]
        sample = [8, 2, 9, 3, 6, 7, 1, 8, 2]
        comparison = request(
            server, "tessera/comparePlans", revision=revision, against=base, input=sample
        )
        print(comparison)
        if (comparison["passed"] and comparison["candidate"]["fullRankings"]
                < comparison["reference"]["fullRankings"]):
            proof = request(server, "tessera/equivalent", revision=revision, against=base)
            print(proof)
            if proof["status"] != "equivalent":
                return
            head = request(
                server, "tessera/promote", revision=revision, expectedHead=base,
                preserve="equivalent",
            )
            print(request(server, "tessera/run", revision=head["head"], input=sample))


if __name__ == "__main__":
    main()
