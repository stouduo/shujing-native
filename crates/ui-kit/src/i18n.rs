//! 界面语言:实现与测试都在 i18n crate(core 与 ui-kit 共用的公共底层),
//! 这里只是转发,既有路径(ui_kit::i18n::* 与宏 ui_kit::t!/ui_kit::tf!)不变。
//! 宏的根级转发见 lib.rs(pub use i18n::t / i18n::tf)。
pub use ::i18n::{english_scope, is_english, set_english, EnglishScope, t};

