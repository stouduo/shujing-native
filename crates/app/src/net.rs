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
    if let Some(ctx) = UI_CTX.get() {
        ctx.request_repaint();
    }
}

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

/// 在后台 tokio 线程上执行 future(不阻塞 UI 帧)。
/// catch_unwind:tokio 把任务 panic 捕进 JoinHandle,句柄丢弃即被静默吞掉,
/// 对应 tab 会永远停在"读取中…"且无任何报错——panic 至少要落日志文件
pub fn spawn<F>(future: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    runtime().spawn(async move {
        if let Err(p) = futures_util::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(future)).await {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "未知 panic".into());
            let line = format!(
                "[{}] 后台任务 panic: {msg}\n",
                std::backtrace::Backtrace::force_capture()
            );
            eprint!("{line}");
            let path = std::env::var("HOME").unwrap_or_default() + "/shujing_panic.log";
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                let _ = f.write_all(line.as_bytes());
            }
        }
        wake_ui();
    });
}

/// 阻塞型任务(大文件解析等):丢进 blocking 池,不占用仅有的 2 个 async worker
pub fn spawn_blocking<F>(f: F)
where
    F: FnOnce() + Send + 'static,
{
    runtime().spawn_blocking(move || {
        f();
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
