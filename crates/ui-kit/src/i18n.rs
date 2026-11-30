//! i18n:界面语言(中/英)。t!("English", "中文") 按当前语言取文案,默认中文;
//! tf!(en 格式串, zh 格式串, 参数..) 是带格式化参数的版本。
//! 宿主按文件逐步迁移;没迁移的字面量原样显示中文。

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

static EN: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// 本线程的语言覆盖。cargo test 多线程并行:全局标志一切换,别的线程里
    /// 断言中文文案的测试就会读到英文而随机失败——测试切语言只许走线程级
    static OVERRIDE: Cell<Option<bool>> = const { Cell::new(None) };
}

/// 用户设置(进程级,所有线程可见)
pub fn set_english(on: bool) {
    EN.store(on, Ordering::Relaxed);
}

pub fn is_english() -> bool {
    OVERRIDE.with(|o| o.get()).unwrap_or_else(|| EN.load(Ordering::Relaxed))
}

/// 只在当前线程切到指定语言,返回的守卫 drop 时恢复之前的值(可嵌套)。
/// 测试用这个,不要动 set_english
#[must_use]
pub fn english_scope(on: bool) -> EnglishScope {
    let prev = OVERRIDE.with(|o| o.replace(Some(on)));
    EnglishScope(prev)
}

/// english_scope 的守卫,存着进入前的覆盖值
#[must_use]
pub struct EnglishScope(Option<bool>);

impl Drop for EnglishScope {
    fn drop(&mut self) {
        OVERRIDE.with(|o| o.set(self.0));
    }
}

/// t!("English", "中文"):按当前语言取文案,默认中文原文。
#[macro_export]
macro_rules! t {
    ($en:expr, $zh:expr $(,)?) => {
        $crate::i18n::t($en, $zh)
    };
}

/// tf!("{} B", "{} 字节", n):带格式化参数的 t!。format! 的格式串必须是
/// 字面量,而 t! 返回运行期变量,所以带参数的文案走这里(宏展开后就是
/// 字面量 format!,编译器照常检查占位符)
#[macro_export]
macro_rules! tf {
    ($en:expr, $zh:expr, $($arg:tt)*) => {
        if $crate::i18n::is_english() {
            format!($en, $($arg)*)
        } else {
            format!($zh, $($arg)*)
        }
    };
    // 没有显式实参:格式串用的是内联命名参数(format!("{e}")),两个分支各自内联捕获
    ($en:expr, $zh:expr $(,)?) => {
        if $crate::i18n::is_english() {
            format!($en)
        } else {
            format!($zh)
        }
    };
}

/// 取文案:en 有英文用英文,否则原样(中文原文即默认语言)。
/// 生命周期跟随入参(调用点都是 'static 字面量,直接使用无碍)
pub fn t<'a>(en: &'a str, zh: &'a str) -> &'a str {
    if is_english() {
        en
    } else {
        zh
    }
}

/// 常用界面文案(en 对 / zh 对)。宿主逐步迁移到 t!()
pub mod strings {
    pub const NEW_CONNECTION_ZH: &str = "新建连接";
    pub const NEW_CONNECTION_EN: &str = "New connection";
    pub const SEARCH_TABLES_ZH: &str = "搜索表";
    pub const SEARCH_TABLES_EN: &str = "Search tables";
    pub const SAVE_ZH: &str = "保存";
    pub const SAVE_EN: &str = "Save";
    pub const CANCEL_ZH: &str = "取消";
    pub const CANCEL_EN: &str = "Cancel";
    pub const CLOSE_ZH: &str = "关闭";
    pub const CLOSE_EN: &str = "Close";
    pub const REFRESH_ZH: &str = "刷新";
    pub const REFRESH_EN: &str = "Refresh";
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() {
        // 本测试线程不该带着别人漏下的覆盖(线程级作用域按设计不会跨线程泄漏)
        assert_eq!(OVERRIDE.with(|o| o.get()), None);
    }

    #[test]
    fn default_is_chinese() {
        fresh();
        assert!(!is_english());
        assert_eq!(t("Tables", "表"), "表");
    }

    /// 守卫 drop 恢复进入前的值;可嵌套(内层 drop 回到外层,而不是清空)
    #[test]
    fn scope_restores_and_nests() {
        fresh();
        assert!(!is_english());
        {
            let _s = english_scope(true);
            assert!(is_english());
            assert_eq!(t("Tables", "表"), "Tables");
            {
                let _inner = english_scope(false);
                assert!(!is_english(), "内层显式切回中文");
                {
                    let _deep = english_scope(true);
                    assert!(is_english());
                }
                assert!(!is_english(), "最内层 drop 后应回到内层的中文");
            }
            assert!(is_english(), "内层 drop 后应回到外层的英文,而不是被清空");
        }
        assert!(!is_english(), "外层 drop 后应恢复默认");
    }

    /// 作用域是线程级的:子线程里切英文,不影响当前线程
    #[test]
    fn scope_is_thread_local() {
        fresh();
        let child = std::thread::spawn(|| {
            let _s = english_scope(true);
            is_english()
        })
        .join()
        .unwrap();
        assert!(child, "子线程内应读到英文");
        assert!(!is_english(), "子线程的切换不该泄漏到本线程");
    }

    /// 两种语言下 t!/tf! 的三种形态:带显式参数、内联命名参数(无显式参数)、尾逗号
    #[test]
    fn macros_switch_by_language() {
        fresh();
        let n = 3;
        let e = "x";
        let both = |en: bool| -> Vec<String> {
            let _s = english_scope(en);
            vec![
                t!("{} items", "{} 个").to_string(),
                tf!("{} bytes", "{} 字节", n),
                tf!("failed: {e}", "失败:{e}"),
                tf!("{} and {}", "{} 和 {}", 1, 2,),
                t!("Copied", "已复制",).to_string(),
            ]
        };
        assert_eq!(both(false), ["{} 个", "3 字节", "失败:x", "1 和 2", "已复制"]);
        assert_eq!(both(true), ["{} items", "3 bytes", "failed: x", "1 and 2", "Copied"]);
    }
}
