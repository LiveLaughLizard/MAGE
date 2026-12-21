"""Sample only the MAGE test process, excluding the synthetic screen and server."""

import os
from pathlib import Path
import statistics
import sys
import time


def sample(proc):
    # The command in parentheses can include spaces.
    fields = (proc / "stat").read_text().rsplit(")", 1)[1].split()
    ticks = int(fields[11]) + int(fields[12])
    status = (proc / "status").read_text().splitlines()
    memory = {s.split(":")[0]: int(s.split()[1]) for s in status
              if s.startswith(("VmRSS:", "VmHWM:"))}
    return time.monotonic(), ticks, memory["VmRSS"], memory["VmHWM"]


proc = Path("/proc") / sys.argv[1]
samples = []
while True:
    try:
        samples.append(sample(proc))
    except (FileNotFoundError, ProcessLookupError, KeyError):
        break
    time.sleep(0.25)

lines = Path(sys.argv[2]).read_text().splitlines()
if len(samples) < 2 or not lines or not lines[-1].endswith("changes"):
    sys.exit("\n".join(lines[-10:]) or "Missing observation metrics.")

start, end = samples[0], samples[-1]
cpu = (end[1] - start[1]) / os.sysconf("SC_CLK_TCK") / (end[0] - start[0])
print(f"{lines[-1]}, CPU {cpu:.1%} of one core over {end[0] - start[0]:.1f}s")
print(f"RSS first/last 5s median and peak (MiB): "
      f"{statistics.median(s[2] for s in samples[:20])/1024:.1f} / "
      f"{statistics.median(s[2] for s in samples[-20:])/1024:.1f} / "
      f"{end[3]/1024:.1f}")
reads = [int(s.split("=")[1]) for s in lines if s.startswith("read_us=")]
times = [int(s.split("=")[1]) for s in lines if s.startswith("delivery_us=")]
gaps = [b - a for a, b in zip(times, times[1:])]
print(f"Reads: {len(reads)}, published previews: {len(times)}")
if gaps:
    print(f"Delivery rate: {1e6/statistics.mean(gaps):.2f} fps")
for label, values in [("Read to delivery", reads), ("Delivery interval", gaps)]:
    if len(values) < 2:
        continue
    p95 = statistics.quantiles(values, n=100, method="inclusive")[94]
    print(f"{label} median/p95/max (ms): {statistics.median(values)/1000:.1f} / "
          f"{p95/1000:.1f} / {max(values)/1000:.1f}")
