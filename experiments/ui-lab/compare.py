"""Measure the two signed macOS prototypes, one visible process at a time."""
import argparse
import ctypes
import os
from pathlib import Path
import re
from statistics import median
import subprocess
import tempfile
import time


def measure(binary, stress):
    with tempfile.TemporaryDirectory(prefix="shujing-lab-bench-") as tmp:
        env = {k: v for k, v in os.environ.items() if not k.startswith("SHUJING_")}
        env.update(HOME=tmp, CFFIXED_USER_HOME=tmp, TMPDIR=tmp, SHUJING_LAB_PROFILE="1")
        if stress:
            env["SHUJING_LAB_STRESS"] = "1"
        read = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True).proc_pid_rusage
        info = (ctypes.c_uint64 * 20)()  # macOS rusage_info_v2
        log = Path(tmp) / "log"
        with log.open("w") as f:
            proc = subprocess.Popen([binary], env=env, stdout=f, stderr=f)
            try:
                n = 10000 if stress else 100
                marker = f"[lab] tables=10 rows={n} first=10001"
                start = time.monotonic()
                while marker not in log.read_text():
                    if proc.poll() is not None or time.monotonic()-start > 35:
                        raise RuntimeError(f"{binary} table did not render. {log.read_text()[-400:]}")
                    time.sleep(0.05)
                trace = []
                for _ in range(50):
                    if proc.poll() is not None:
                        raise RuntimeError(f"{binary.name} 在采样完成前退出，退出码 {proc.returncode}。请在测试时保持窗口打开。")
                    if read(proc.pid, 2, ctypes.byref(info)) != 0:
                        raise OSError(ctypes.get_errno(), "proc_pid_rusage")
                    trace.append(info[9]/1048576)
                    time.sleep(0.2)
                result = subprocess.check_output(["vmmap", "-summary", str(proc.pid)], text=True)
                peak = re.search(r"Physical footprint \(peak\):\s+(\S+)", result)[1]
                if "panicked" in log.read_text():
                    raise RuntimeError(f"{binary.name} code={proc.poll()} errno={ctypes.get_errno()} samples={len(trace)} {log.read_text()[-400:]}")
                print(f"{binary.name} rows={n} idle={median(trace[-25:]):.1f} MiB peak={peak}",
                      flush=True)
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait(timeout=5)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("package_dir", type=Path)
    cli.add_argument("--rounds", type=int, default=1)
    args = cli.parse_args()
    for run in range(args.rounds):
        engines = ("CPUI", "GPUI") if run % 2 == 0 else ("GPUI", "CPUI")
        for stress in (False, True):
            for engine in engines:
                exe = args.package_dir / f"数镜 {engine}.app/Contents/MacOS/shujing-{engine.lower()}"
                measure(exe.resolve(strict=True), stress)
