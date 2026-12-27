"""Measure native UI startup, idle CPU, scrolling and recovery on macOS."""
import argparse
import ctypes
from itertools import permutations
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import tempfile
import time


def usage(pid):
    data = (ctypes.c_uint64 * 20)()
    if read_usage(pid, 2, ctypes.byref(data)) != 0:
        raise OSError(ctypes.get_errno(), "proc_pid_rusage")
    # macOS rusage_info_v2 returns user and system time in Mach ticks.
    seconds = (data[2] + data[3]) * timebase[0] / timebase[1] / 1e9
    return seconds, data[9] / 1048576


def wait_for(proc, log, start, marker):
    while True:
        elapsed = time.monotonic() - start
        text = log.read_text()
        if proc.poll() is not None or elapsed > 25:
            raise RuntimeError(
                f"{proc.args[0]} closed or timed out after {elapsed:.2f}s, "
                f"exit={proc.poll()}. {text[-300:]}"
            )
        for line in text.splitlines(keepends=True):
            if marker in line and line.endswith("\n"):
                return elapsed, line.strip()
        time.sleep(0.002)


def idle_cpu(pid, seconds):
    start = time.monotonic()
    cpu, _ = usage(pid)
    time.sleep(seconds)
    end, _ = usage(pid)
    return 100 * (end - cpu) / (time.monotonic() - start)


def recovery_probe(proc, log):
    time.sleep(2)
    cpu = idle_cpu(proc.pid, 4)
    print(f"[baseline] idle_cpu_pct={cpu:.3f} footprint_mib={usage(proc.pid)[1]:.1f}", flush=True)
    if "[scroll]" in log.read_text():
        raise RuntimeError("App loaded too late to measure idle CPU before the first scroll")
    with log.open() as stream:
        for n in range(1, 4):
            deadline = time.monotonic() + 45
            while True:
                line = stream.readline()
                if proc.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError(f"{proc.args[0]} stopped or timed out in round {n}")
                if not line:
                    time.sleep(0.01)
                    continue
                if line.startswith("[interval]"):
                    print(f"{line.strip()} footprint_mib={usage(proc.pid)[1]:.1f}", flush=True)
                elif line.startswith(("[lab]", "[scroll]", "[motion]", "[egui]")):
                    print(line.strip(), flush=True)
                if line.startswith("[motion]"):
                    break
            first = idle_cpu(proc.pid, 1)
            idle = idle_cpu(proc.pid, 5)
            print(
                f"[pause] round={n} first_second_pct={first:.3f} idle_cpu_pct={idle:.3f} "
                f"footprint_mib={usage(proc.pid)[1]:.1f}", flush=True,
            )
            metrics = dict(item.split("=") for item in line.split()[1:])
            if metrics["advanced"] != metrics["samples"] or int(metrics["last"]) < 2400:
                raise RuntimeError("Incomplete scrolling run")


def run(exe, motion, recovery=False, *, save_demo=None, load_demo=None, staging=False, fixture_only=False):
    with tempfile.TemporaryDirectory(prefix="sj-perf-") as tmp:
        env = {k: v for k, v in os.environ.items() if not k.startswith("SHUJING_")}
        env.update(HOME=tmp, CFFIXED_USER_HOME=tmp, TMPDIR=tmp, SHUJING_LAB_PROFILE="1")
        if staging:
            env["SHUJING_WGPU_UPLOAD"] = "staging"
        if motion:
            env.update(SHUJING_LAB_STRESS="1", SHUJING_LAB_MOTION="1")
        if recovery:
            env["SHUJING_LAB_RECOVERY"] = "1"
        if load_demo:
            env.update(SHUJING_AUTOOPEN=str(load_demo), SHUJING_THEME="light")
        log = Path(tmp) / "log"
        with log.open("w") as f:
            start = time.monotonic()
            proc = subprocess.Popen([str(exe)], env=env, stdout=f, stderr=f)
            try:
                rows = 10000 if motion else 100
                first, _ = wait_for(proc, log, start, f"[lab] tables=10 rows={rows} first=10001")
                if save_demo:
                    # Both lab renderers commit the fixture and reopen it read-only.
                    (db,) = Path(tmp).glob("*/lab.db")
                    shutil.copyfile(db, save_demo)
                    if fixture_only:
                        return
                if recovery:
                    recovery_probe(proc, log)
                elif motion:
                    _, result = wait_for(proc, log, start, "[motion] ")
                    print(exe.name, result, flush=True)
                    metrics = dict(item.split("=") for item in result.split()[1:])
                    if int(metrics["last"]) < 530 or metrics["advanced"] != metrics["samples"]:
                        raise RuntimeError("Incomplete scrolling run")
                else:
                    time.sleep(2.0)
                    begin = time.monotonic()
                    cpu, _ = usage(proc.pid)
                    memory = []
                    for _ in range(30):
                        time.sleep(0.1)
                        current, footprint = usage(proc.pid)
                        memory.append(footprint)
                    busy = 100 * (current - cpu) / (time.monotonic() - begin)
                    print(
                        f"{exe.name} start_to_first_row_ms={1000 * first:.1f} "
                        f"idle_cpu_pct={busy:.3f} idle_mib={statistics.median(memory):.1f} "
                        f"binary_mib={exe.stat().st_size / 1048576:.2f}",
                        flush=True,
                    )
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.wait(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path, nargs="?", help="macOS package directory for idle or both")
    parser.add_argument("--rounds", type=int, default=1)
    parser.add_argument("--mode", choices=("motion", "idle", "both", "recovery", "compare", "paired"), default="both")
    parser.add_argument(
        "--frontends", nargs="+", choices=("gpui", "egui", "cpui"),
        help="compare or paired mode, in initial launch order (defaults to cpui egui)",
    )
    parser.add_argument(
        "--compare-uploads", action="store_true",
        help="run one egui probe with staging and default mesh uploads, in alternating order",
    )
    args = parser.parse_args()
    if args.compare_uploads and (args.frontends or args.mode not in ("compare", "paired")):
        parser.error("--compare-uploads requires paired or compare mode without --frontends")
    if args.frontends and args.mode not in ("compare", "paired"):
        parser.error("--frontends requires --mode compare or paired")
    if args.package is None and args.mode in ("idle", "both"):
        parser.error("the package directory is required for idle and both")
    if args.rounds < 1:
        parser.error("--rounds must be positive")
    timebase = (ctypes.c_uint32 * 2)()
    if ctypes.CDLL(None).mach_timebase_info(ctypes.byref(timebase)) != 0:
        raise RuntimeError("Unable to read macOS clock timebase")
    read_usage = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True).proc_pid_rusage
    target = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
    if args.mode in ("paired", "compare"):
        names = args.frontends or ["cpui", "egui"]
        if len(set(names)) != len(names) or names[0] == "egui":
            parser.error("choose distinct frontends, starting with gpui or cpui to generate the demo")
        binaries = {
            "egui": Path(__file__).resolve().parents[2] / "target/release/shujing-egui-probe",
            "cpui": target / "release/shujing-cpui",
            "gpui": target / "release/shujing-gpui",
        }
        # Use each launch order once per cycle. The first lab process creates
        # the fixture. All following processes receive the same SQLite data.
        if args.compare_uploads:
            names = ["staging", "default"]
            binaries.update(staging=binaries["egui"], default=binaries["egui"])
        orders = list(permutations(names))
        with tempfile.TemporaryDirectory(prefix="sj-demo-") as folder:
            db = Path(folder) / "demo.db"
            if args.compare_uploads:
                run(binaries["cpui"].resolve(strict=True), True, save_demo=db, fixture_only=True)
            for i in range(args.rounds):
                for name in orders[i % len(orders)]:
                    exe = binaries[name].resolve(strict=True)
                    label = name if args.compare_uploads else exe.name
                    print(f"[app] {label} pair={i + 1}", flush=True)
                    demo = {"load_demo": db} if db.exists() else {"save_demo": db}
                    run(exe, True, recovery=args.mode == "compare", staging=name == "staging", **demo)
        raise SystemExit(0)
    for i in range(args.rounds):
        if args.mode == "recovery":
            run((target / "release/shujing-cpui").resolve(strict=True), True, recovery=True)
            continue
        for motion in (True, False):
            if args.mode != "both" and motion != (args.mode == "motion"):
                continue
            for name in (("GPUI", "CPUI") if i % 2 else ("CPUI", "GPUI")):
                base = target / "release" if motion else args.package / f"数镜 {name}.app/Contents/MacOS"
                run((base / f"shujing-{name.lower()}").resolve(strict=True), motion)
