"""在 macOS 的独立临时目录测量本地数镜构建。运行时会打开测试窗口。"""

import argparse
import base64
import ctypes
import os
from pathlib import Path
import random
import re
import shutil
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time


def prepare_db(path, count, random_text):
    rng = random.Random(33)

    def note():
        if random_text:
            data = rng.getrandbits(900 * 8).to_bytes(900, "little")
            return base64.b64encode(data).decode("ascii")
        return "data" * (30 if count <= 10 else 300)

    db = sqlite3.connect(path)
    try:
        for table in range(count):
            name = f"sample_{table:03}"
            db.execute(f"CREATE TABLE {name} (id INTEGER PRIMARY KEY, title TEXT, "
                       "category TEXT, price REAL, note TEXT)")
            db.executemany(f"INSERT INTO {name} VALUES (?, ?, ?, ?, ?)", (
                (i, f"item_{i}", "华东", i / 3, note())
                for i in range(1, 1001 if count <= 10 else 101)
            ))
        db.commit()
    finally:
        db.close()


def measure(exe, count, random_text, root):
    env = {k: v for k, v in os.environ.items() if not k.startswith("SHUJING_")}
    env.update(HOME=str(root), CFFIXED_USER_HOME=str(root))
    if count:
        path = root / "bench.db"
        prepare_db(path, count, random_text)
        env["SHUJING_AUTOOPEN"] = str(path)

    # macOS sys/resource.h 的 RUSAGE_INFO_V2，UUID 占两个 u64，ri_phys_footprint 在下标 9。
    rusage = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True).proc_pid_rusage
    info = (ctypes.c_uint64 * 20)()
    log = root / "process.log"
    with log.open("w") as output:
        proc = subprocess.Popen([exe], env=env, stdout=output, stderr=output)
        try:
            trace = []
            start = time.monotonic()
            ready = None
            while time.monotonic() - start < 45:
                if proc.poll() is not None:
                    raise RuntimeError(log.read_text()[-500:])
                if rusage(proc.pid, 2, ctypes.byref(info)) != 0:
                    raise OSError(ctypes.get_errno(), "proc_pid_rusage")
                mib = info[9] / 1048576
                if ready is None and mib >= 50:
                    ready = time.monotonic()
                if ready is not None:
                    trace.append(mib)
                    if time.monotonic() - ready >= 18:
                        break
                time.sleep(0.2)
            if len(trace) < 75:
                raise RuntimeError("采样不足，请在系统负载较低时重试")
            result = log.read_text()
            if "panicked" in result or (count and f"tables={count}\n" not in result):
                raise RuntimeError(result[-500:])
            label = "随机文本" if random_text else "重复文本" if count else "空窗口"
            print(f"{count} 张表 {label}  末 5 秒中位数 {statistics.median(trace[-25:]):.1f} MiB",
                  flush=True)
            for command in (["vmmap", "-summary"], ["footprint", "-p"]):
                report = subprocess.check_output([*command, str(proc.pid)], text=True)
                for line in report.splitlines():
                    if line.startswith("Physical footprint") or line.strip().endswith(
                        ("IOSurface", "Malloc Small", "Malloc Large")
                    ):
                        print(line, flush=True)
            # 最后再运行 heap，避免采样过程打断正常的内存回收。
            if shutil.which("heap"):
                heap = subprocess.run(["heap", "-sortBySize", str(proc.pid)],
                                      capture_output=True, text=True)
                sizes = re.search(r"All zones: (\d+) nodes \((\d+) bytes\)", heap.stdout)
                if sizes:
                    print(f"已分配的堆内存 {int(sizes[2]) / 1048576:.1f} MiB，"
                          f"共 {sizes[1]} 个分配块", flush=True)
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path, help="本地构建的可执行文件路径")
    args = parser.parse_args()
    exe = args.executable.resolve()
    if sys.platform != "darwin" or not exe.is_file() or "target" not in exe.parts or exe.parts[1] == "Volumes":
        parser.error("仅支持 macOS 上 target 目录下的本地构建，请勿使用挂载的 DMG")
    for n, randomized in ((0, False), (10, False), (300, False), (300, True)):
        with tempfile.TemporaryDirectory(prefix="shujing-memory-") as directory:
            measure(exe, n, randomized, Path(directory))
