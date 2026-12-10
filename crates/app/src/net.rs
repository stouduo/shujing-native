//! 异步桥:egui 帧循环(同步)+ tokio 后台任务(数据库 IO)。
//! 任务结果经 mpsc 投递,update() 每帧消费并 request_repaint。

use std::sync::OnceLock;

static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

pub fn runtime() -> &'static tokio::runtime::Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2) // 纯 DB IO,不需要核数个线程;线程栈与调度器都占内存
            .enable_all()
            .build()
            .expect("tokio runtime")
    })
}

static UI_CTX: OnceLock<egui::Context> = OnceLock::new();

/// App 启动时登记 UI 上下文:后台任务完成后唤醒一帧去消费 mpsc 事件。
/// 以前这件事靠主题跟随/自动备份的 1s 空转帧顺带做——那会把 Metal 驱动的
/// 图形私有池(~90MB,实测)钉在峰值不回收,空转帧已移除,必须自己唤醒。
pub fn set_ui_ctx(ctx: egui::Context) {
    let _ = UI_CTX.set(ctx);
}

fn wake_ui() {
    // 计数器给测试用:断言 panic 路径也执行了唤醒(不能只靠 ctx flag,并行测试会互相污染)
    WAKE_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    if let Some(ctx) = UI_CTX.get() {
        ctx.request_repaint();
    }
}

pub(crate) static WAKE_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 把 malloc 的空闲页立即还给系统(macOS 专有;其他平台空操作)。
/// 进程空闲时零分配,malloc 不会主动回收刚释放的页——实测 600 个标签加载完静置时
/// 活对象只有 34MB(heap 工具),malloc 常驻却停在 112MB(旧包 81MB);归还后 82–88MB,
/// 与旧包持平。数据落地 / 关标签后主动收一次,不让新布局的取数路径多留一截
pub fn trim_heap() {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut core::ffi::c_void, size: usize) -> usize;
        }
        // SAFETY: 内存压力时系统对每个进程都会做的事;zone 传空 = 默认分配器(即 Rust 全局分配器)
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

/// 是否到了该归还空闲页的时刻(至多 `gap_ms` 一次,防「刚归还又大分配」的缺页抖动)
pub(crate) fn trim_due(now_ms: i64, last_ms: i64, gap_ms: i64) -> bool {
    now_ms.saturating_sub(last_ms) >= gap_ms
}

/// panic 消息格式化 + 落 ~/shujing_panic.log(spawn 与 spawn_blocking 共用)
fn log_panic(kind: &str, p: Box<dyn std::any::Any + Send>) {
    let msg = p
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "未知 panic".into());
    let line = format!(
        "[{}] 后台任务({kind}) panic: {msg}\n",
        std::backtrace::Backtrace::force_capture()
    );
    eprint!("{line}");
    let path = std::env::var("HOME").unwrap_or_default() + "/shujing_panic.log";
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// 在后台 tokio 线程上执行 future(不阻塞 UI 帧)。
/// catch_unwind:tokio 把任务 panic 捕进 JoinHandle,句柄丢弃即被静默吞掉,
/// 对应 tab 会永远停在"读取中…"且无任何报错——panic 至少要落日志文件
pub fn spawn<F>(future: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    runtime().spawn(async move {
        if let Err(p) = futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(future)).await {
            log_panic("async", p);
        }
        wake_ui();
    });
}

/// 阻塞型任务(大文件解析等):丢进 blocking 池,不占用仅有的 2 个 async worker
/// catch_unwind 与 spawn 对称:blocking 任务 panic 同样会被静默吞掉,而调用方
/// 全是文件解析等易 panic 操作;1Hz 空转帧时代靠空转兜底 UI 刷新,现在不兜了——
/// 不捕获 = 永久卡"读取中"且零日志(wake_ui 在 catch_unwind 之后,成败都唤醒)
pub fn spawn_blocking<F>(f: F)
where
    F: FnOnce() + Send + 'static,
{
    runtime().spawn_blocking(move || {
        if let Err(p) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
            log_panic("blocking", p);
        }
        wake_ui();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_due_throttles() {
        assert!(trim_due(10_000, 0, 2_000), "从未归还过:到期");
        assert!(!trim_due(11_999, 10_000, 2_000), "节流期内不再归还");
        assert!(trim_due(12_000, 10_000, 2_000), "满 2s 再次到期");
        assert!(!trim_due(9_000, 10_000, 2_000), "时钟回拨不误触发");
    }

    /// 真调一次系统接口(非 macOS 是空操作):大量小块释放后归还不死锁、不 panic
    #[test]
    fn trim_heap_is_safe_after_large_free() {
        let big: Vec<Vec<String>> = (0..100_000).map(|i| vec![format!("cell-{i}-值")]).collect();
        drop(big);
        trim_heap();
        trim_heap();
    }
}

#[cfg(test)]
mod blocking_panic_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DONE: AtomicUsize = AtomicUsize::new(0);

    /// blocking 任务 panic 不能外泄(带崩进程),且 wake_ui 仍要执行(否则 UI 永久卡"读取中")。
    /// 两个路径合在一个测试里顺序跑:WAKE_COUNT 是全局计数,并行测试会互相污染基线
    #[test]
    fn spawn_blocking_paths_run_and_wake() {
        // ── panic 路径 ──
        let n0 = WAKE_COUNT.load(Ordering::SeqCst);
        spawn_blocking(|| {
            DONE.fetch_add(1, Ordering::SeqCst);
            panic!("blocking 探针 panic");
        });
        // 轮询等任务跑完(spawn_blocking 在独立线程)
        for _ in 0..50 {
            if DONE.load(Ordering::SeqCst) > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(DONE.load(Ordering::SeqCst), 1, "闭包应已执行到 panic 点");
        // log_panic 在 wake 之前要做符号化(CI macos runner 上可达秒级),固定 sleep 会 flake,
        // 轮询等 wake(上限 3s)
        for _ in 0..150 {
            if WAKE_COUNT.load(Ordering::SeqCst) > n0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(DONE.load(Ordering::SeqCst), 1, "panic 后不应重复执行");
        assert!(
            WAKE_COUNT.load(Ordering::SeqCst) > n0,
            "panic 后 wake_ui 必须仍执行,否则 UI 永久卡\"读取中\""
        );
        // 走到这里 = 测试进程没被 panic 击穿,catch_unwind 生效

        // ── 正常路径 ──
        let n1 = WAKE_COUNT.load(Ordering::SeqCst);
        let n = std::sync::Arc::new(AtomicUsize::new(0));
        let n2 = n.clone();
        spawn_blocking(move || {
            n2.fetch_add(1, Ordering::SeqCst);
        });
        for _ in 0..50 {
            if n.load(Ordering::SeqCst) > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(n.load(Ordering::SeqCst), 1);
        assert!(WAKE_COUNT.load(Ordering::SeqCst) > n1, "正常完成后也要唤醒");
    }
}
