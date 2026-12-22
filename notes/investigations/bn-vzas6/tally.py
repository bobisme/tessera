import glob, json, os, subprocess
from collections import Counter

R = "/tmp/opencode/ready/"
T = "/tmp/opencode/ready-bin/tessera"
large = attempts = helped = small = 0
costly = []
for p in sorted(glob.glob(R + "*/meta.json")):
    d = os.path.dirname(p)
    m = json.load(open(p))
    t = subprocess.run([T, "test", d + "/port.tes"], capture_output=True, text=True)
    c = subprocess.run([T, "check", d + "/port.tes", "--no-lean"], capture_output=True, text=True)
    w = Counter(x.get("cost") for x in m["workarounds"])
    a = m["attempts"]
    if w["large"]:
        costly.append(m["id"])
    large += w["large"]
    small += w["small"]
    attempts += len(a)
    helped += sum(bool(x.get("helped")) for x in a)
    last = (t.stdout + t.stderr).strip().split("\n")[-1][:60]
    print(os.path.basename(d), "test", t.returncode, "check", c.returncode, dict(w), "attempts", len(a), "|", last)
print("ports with large:", len(costly), "large", large, "small", small, "attempts", attempts, "helped", helped)
